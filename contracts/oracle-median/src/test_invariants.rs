//! Property 4 (pre-audit invariants, 22 November 2026): oracle-median against a reference model.
//!
//! For randomly drawn cases (prices, decimals of each source and of the output, ages, future
//! timestamps, missing or failing sources, single-source mode, bounded divergence), the contract
//! must return exactly what the model returns: the same price or the same error code. The model
//! computes in 256 bits (the host's `I256`) in "multiply then divide" order, independently of the
//! contract code (divide first, checked i128). No case may make the contract panic.
extern crate std;

use super::*;
use interfaces::sep40::Asset as AssetI;
use mocks::oracle::{Asset as AssetM, MaquetteOracle, MaquetteOracleClient};
use proptest::prelude::*;
use proptest::test_runner::Config;
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Ledger},
    Address, Env, I256,
};

const T0: u64 = 1_800_000_000;

fn config(defaut: u32) -> Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(defaut);
    Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    }
}

#[derive(Debug, Clone)]
struct Releve {
    present: bool,
    panne: bool,
    decimales: u32,
    prix: i128,
    /// Age of the reading in seconds; negative = timestamp in the future.
    age: i64,
}

#[derive(Debug, Clone)]
struct Cas {
    a: Releve,
    b: Releve,
    source_unique: bool,
    age_max_a: u64,
    age_max_b: u64,
    ecart_bps: u32,
    decimales: u32,
    pause: bool,
}

fn prix() -> impl Strategy<Value = i128> {
    prop_oneof![
        1 => -5i128..=0,
        4 => 1i128..1_000_000,
        4 => 1_000_000i128..100_000_000_000_000_000_000,
        1 => (i128::MAX / 1_000_000)..=i128::MAX,
    ]
}

fn releve() -> impl Strategy<Value = Releve> {
    (
        prop::bool::weighted(0.95),
        prop::bool::weighted(0.05),
        prop_oneof![8 => 0u32..=18, 2 => 19u32..=32],
        prix(),
        prop_oneof![1 => -120i64..0, 8 => 0i64..100_000, 1 => 100_000i64..700_000],
    )
        .prop_map(|(present, panne, decimales, prix, age)| Releve {
            present,
            panne,
            decimales,
            prix,
            age,
        })
}

fn cas() -> impl Strategy<Value = Cas> {
    (
        releve(),
        releve(),
        prop::bool::weighted(0.15),
        1u64..=AGE_MAX_PLAFOND_S,
        1u64..=AGE_MAX_PLAFOND_S,
        1u32..=ECART_PLAFOND_BPS,
        0u32..=DECIMALES_PLAFOND,
        prop::bool::weighted(0.03),
    )
        .prop_map(
            |(a, b, source_unique, age_max_a, age_max_b, ecart_bps, decimales, pause)| Cas {
                a,
                b,
                source_unique,
                age_max_a,
                age_max_b,
                ecart_bps,
                decimales,
                pause,
            },
        )
}

/// Model of one source: normalised price or error, following the specified order of checks.
fn modele_source(
    env: &Env,
    r: &Releve,
    age_max: u64,
    vers: u32,
    e: (Erreur, Erreur, Erreur),
) -> Result<(i128, u64), Erreur> {
    let (absent, en_erreur, perime) = e;
    if r.panne {
        return Err(en_erreur);
    }
    if !r.present {
        return Err(absent);
    }
    if r.prix <= 0 {
        return Err(Erreur::PrixInvalide);
    }
    let ts = (T0 as i64 - r.age) as u64;
    if ts > T0 + TOLERANCE_FUTUR_S {
        return Err(Erreur::HorodatageFutur);
    }
    if T0.saturating_sub(ts) > age_max {
        return Err(perime);
    }
    if r.decimales > DECIMALES_SOURCE_PLAFOND {
        return Err(Erreur::DecimalesInvalides);
    }
    let dix = I256::from_i32(env, 10);
    let n = I256::from_i128(env, r.prix)
        .mul(&dix.pow(vers))
        .div(&dix.pow(r.decimales));
    match n.to_i128() {
        None => Err(Erreur::Debordement),
        Some(0) => Err(Erreur::PrixInvalide),
        Some(p) => Ok((p, ts)),
    }
}

fn modele(env: &Env, c: &Cas) -> Result<(i128, u64, u32), Erreur> {
    if c.pause {
        return Err(Erreur::EnPause);
    }
    let (pa, ta) = modele_source(
        env,
        &c.a,
        c.age_max_a,
        c.decimales,
        (
            Erreur::PrixAbsentReflector,
            Erreur::SourceReflectorEnErreur,
            Erreur::PrixPerimeReflector,
        ),
    )?;
    if c.source_unique {
        return Ok((pa, ta, 1));
    }
    let (pb, tb) = modele_source(
        env,
        &c.b,
        c.age_max_b,
        c.decimales,
        (
            Erreur::PrixAbsentRedstone,
            Erreur::SourceRedstoneEnErreur,
            Erreur::PrixPerimeRedstone,
        ),
    )?;
    // Divergence: |a - b| × 10,000 > min × bps; the contract computes in checked i128 (named overflow error).
    let ecart = I256::from_i128(env, (pa - pb).abs()).mul(&I256::from_i32(env, 10_000));
    let borne = I256::from_i128(env, pa.min(pb)).mul(&I256::from_i128(env, c.ecart_bps as i128));
    if ecart.to_i128().is_none() || borne.to_i128().is_none() {
        return Err(Erreur::Debordement);
    }
    if ecart > borne {
        return Err(Erreur::EcartTropGrand);
    }
    let somme = I256::from_i128(env, pa).add(&I256::from_i128(env, pb));
    let m = somme.to_i128().ok_or(Erreur::Debordement)? / 2;
    // The median stays between the two sources, within half the divergence of each.
    assert!(m >= pa.min(pb) && m <= pa.max(pb));
    Ok((m, ta.min(tb), 2))
}

fn jouer(c: &Cas) {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let xlm = Address::generate(&env);
    let a = MaquetteOracleClient::new(&env, &env.register(MaquetteOracle, (c.a.decimales,)));
    let b = MaquetteOracleClient::new(&env, &env.register(MaquetteOracle, (c.b.decimales,)));
    let ts = |r: &Releve| (T0 as i64 - r.age) as u64;
    if c.a.present {
        a.regler_prix(&AssetM::Other(symbol_short!("XLM")), &c.a.prix, &ts(&c.a));
    }
    if c.b.present {
        b.regler_prix(&AssetM::Stellar(xlm.clone()), &c.b.prix, &ts(&c.b));
    }
    a.regler_panne(&c.a.panne);
    b.regler_panne(&c.b.panne);
    let p = Parametres {
        age_max_reflector_s: c.age_max_a,
        age_max_redstone_s: c.age_max_b,
        ecart_max_bps: c.ecart_bps,
        decimales: c.decimales,
    };
    let admin = Address::generate(&env);
    let oracle = OracleMedianeClient::new(&env, &env.register(OracleMediane, (admin, p)));
    let redstone = if c.source_unique {
        SourceRedstone::Aucune
    } else {
        SourceRedstone::Flux(Source {
            contrat: b.address.clone(),
            actif: AssetI::Stellar(xlm.clone()),
        })
    };
    oracle.set_flux(
        &xlm,
        &FluxActif {
            reflector: Source {
                contrat: a.address.clone(),
                actif: AssetI::Other(symbol_short!("XLM")),
            },
            redstone,
        },
    );
    oracle.set_pause(&c.pause);
    env.set_auths(&[]);
    let obtenu = match oracle.try_lecture(&xlm) {
        Ok(Ok(l)) => Ok((l.prix, l.horodatage, l.sources)),
        Err(Ok(e)) => Err(e),
        autre => panic!("erreur d'hôte, le contrat a paniqué : {autre:?} pour {c:?}"),
    };
    assert_eq!(obtenu, modele(&env, c), "{c:?}");
    // `price` returns the same as `lecture` (reading).
    match oracle.try_price(&xlm) {
        Ok(Ok((p, t))) => assert_eq!(Ok((p, t)), obtenu.map(|(p, t, _)| (p, t))),
        Err(Ok(e)) => assert_eq!(Err(e), obtenu),
        autre => panic!("price : {autre:?}"),
    }
}

proptest! {
    #![proptest_config(config(512))]

    #[test]
    fn p4_oracle_conforme_au_modele(c in cas()) {
        jouer(&c);
    }
}

fn base() -> Cas {
    let r = Releve {
        present: true,
        panne: false,
        decimales: 14,
        prix: 13_000_000_000_000,
        age: 60,
    };
    Cas {
        a: r.clone(),
        b: Releve {
            decimales: 8,
            prix: 13_010_000,
            age: 6_000,
            ..r
        },
        source_unique: false,
        age_max_a: 900,
        age_max_b: 46_800,
        ecart_bps: 200,
        decimales: 14,
        pause: false,
    }
}

/// The required scenarios, named (the random cases cover them as well).
#[test]
fn p4_scenarios_nommes() {
    let env = Env::default();
    let mut c = base();
    jouer(&c);
    assert_eq!(modele(&env, &c).map(|x| x.2), Ok(2));
    // Each source stale, then both: the first failing check is the one reported.
    c.a.age = 901;
    assert_eq!(modele(&env, &c), Err(Erreur::PrixPerimeReflector));
    jouer(&c);
    c = base();
    c.b.age = 46_801;
    assert_eq!(modele(&env, &c), Err(Erreur::PrixPerimeRedstone));
    jouer(&c);
    c.a.age = 901;
    assert_eq!(modele(&env, &c), Err(Erreur::PrixPerimeReflector));
    jouer(&c);
    // Divergence above the bound (2%): rejected; exactly on the bound: accepted.
    c = base();
    c.b.prix = 13_260_001; // 2.00001%
    assert_eq!(modele(&env, &c), Err(Erreur::EcartTropGrand));
    jouer(&c);
    c.b.prix = 13_260_000;
    assert!(modele(&env, &c).is_ok());
    jouer(&c);
    // One source missing: fail closed (rejected), unless the admin chose single-source mode.
    c = base();
    c.b.present = false;
    assert_eq!(modele(&env, &c), Err(Erreur::PrixAbsentRedstone));
    jouer(&c);
    c.source_unique = true;
    assert_eq!(modele(&env, &c).map(|x| x.2), Ok(1));
    jouer(&c);
    c = base();
    c.b.panne = true;
    assert_eq!(modele(&env, &c), Err(Erreur::SourceRedstoneEnErreur));
    jouer(&c);
    // Future timestamp: 30 s tolerated, rejected beyond that.
    c = base();
    c.a.age = -30;
    assert!(modele(&env, &c).is_ok());
    jouer(&c);
    c.a.age = -31;
    assert_eq!(modele(&env, &c), Err(Erreur::HorodatageFutur));
    jouer(&c);
    // Extreme prices and decimals: named overflow error, never a wrong price.
    c = base();
    c.decimales = 18;
    c.a.decimales = 0;
    c.a.prix = i128::MAX / 10;
    assert_eq!(modele(&env, &c), Err(Erreur::Debordement));
    jouer(&c);
    c = base();
    c.a.decimales = 31;
    assert_eq!(modele(&env, &c), Err(Erreur::DecimalesInvalides));
    jouer(&c);
    c = base();
    c.b.decimales = 30;
    c.b.prix = 1; // $10^-30: rounds to zero at 14 decimals, rejected
    assert_eq!(modele(&env, &c), Err(Erreur::PrixInvalide));
    jouer(&c);
}
