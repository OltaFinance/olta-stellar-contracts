//! Tests for oracle-median, with two SEP-40 mocks (Reflector 14 decimals, RedStone 8).
extern crate std;

use super::*;
use interfaces::sep40::Asset as AssetI;
use mocks::oracle::{Asset as AssetM, MaquetteOracle, MaquetteOracleClient};
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
    Address, Env, IntoVal,
};

const T0: u64 = 1_800_000_000;

struct Banc<'a> {
    env: Env,
    admin: Address,
    xlm: Address,
    reflector: MaquetteOracleClient<'a>,
    redstone: MaquetteOracleClient<'a>,
    oracle: OracleMedianeClient<'a>,
}

fn params() -> Parametres {
    Parametres {
        age_max_reflector_s: 900,
        age_max_redstone_s: 46_800,
        ecart_max_bps: 200,
        decimales: 14,
    }
}

/// XLM: Reflector `Other(XLM)` at $0.17 (14 decimals), RedStone `Stellar(xlm)` at $0.1702 (8 decimals).
fn banc<'a>() -> Banc<'a> {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    let admin = Address::generate(&env);
    let xlm = Address::generate(&env);
    let reflector = MaquetteOracleClient::new(&env, &env.register(MaquetteOracle, (14u32,)));
    let redstone = MaquetteOracleClient::new(&env, &env.register(MaquetteOracle, (8u32,)));
    reflector.regler_prix(
        &AssetM::Other(symbol_short!("XLM")),
        &17_000_000_000_000,
        &(T0 - 100),
    );
    redstone.regler_prix(&AssetM::Stellar(xlm.clone()), &17_020_000, &(T0 - 5_000));
    let oracle = OracleMedianeClient::new(
        &env,
        &env.register(OracleMediane, (admin.clone(), params())),
    );
    env.mock_all_auths();
    oracle.set_flux(
        &xlm,
        &flux_deux_sources(&reflector.address, &redstone.address, &xlm),
    );
    env.set_auths(&[]);
    Banc {
        env,
        admin,
        xlm,
        reflector,
        redstone,
        oracle,
    }
}

fn flux_deux_sources(reflector: &Address, redstone: &Address, xlm: &Address) -> FluxActif {
    FluxActif {
        reflector: Source {
            contrat: reflector.clone(),
            actif: AssetI::Other(symbol_short!("XLM")),
        },
        redstone: SourceRedstone::Flux(Source {
            contrat: redstone.clone(),
            actif: AssetI::Stellar(xlm.clone()),
        }),
    }
}

/// Extracts the contract error code from a `try_` call.
fn err<T, C>(r: Result<T, Result<Erreur, C>>) -> Erreur {
    match r {
        Err(Ok(e)) => e,
        Ok(_) => panic!("erreur de contrat attendue, l'appel a réussi"),
        Err(Err(_)) => panic!("erreur de contrat attendue, erreur d'hôte reçue"),
    }
}

// ----- Nominal path -----

#[test]
fn mediane_nominale_et_horodatage_le_plus_ancien() {
    let b = banc();
    let (prix, ts) = b.oracle.price(&b.xlm);
    // (17_000_000_000_000 + 17_020_000 × 10^6) / 2
    assert_eq!(prix, 17_010_000_000_000);
    assert_eq!(ts, T0 - 5_000);
    let l = b.oracle.lecture(&b.xlm);
    assert_eq!(l.sources, 2);
    assert_eq!(l.prix_reflector, 17_000_000_000_000);
    assert_eq!(l.prix_redstone, 17_020_000_000_000);
    assert_eq!(l.decimales, 14);
    assert_eq!(b.oracle.decimals(), 14);
}

#[test]
fn normalisation_vers_huit_decimales() {
    let b = banc();
    let mut p = params();
    p.decimales = 8;
    b.env.mock_all_auths();
    b.oracle.set_parametres(&p);
    let (prix, _) = b.oracle.price(&b.xlm);
    assert_eq!(prix, 17_010_000);
}

#[test]
fn redstone_change_de_decimales_en_cours_de_route() {
    // RedStone may raise its decimals when a more precise feed is added (AUDIT_SEP40.md).
    let b = banc();
    b.redstone.regler_decimales(&10);
    b.redstone
        .regler_prix(&AssetM::Stellar(b.xlm.clone()), &1_702_000_000, &(T0 - 10));
    let (prix, _) = b.oracle.price(&b.xlm);
    assert_eq!(prix, 17_010_000_000_000);
}

// ----- Freshness guards -----

#[test]
fn reflector_perime_refuse_et_limite_exacte_acceptee() {
    let b = banc();
    b.reflector.regler_prix(
        &AssetM::Other(symbol_short!("XLM")),
        &17_000_000_000_000,
        &(T0 - 900),
    );
    assert!(
        b.oracle.try_price(&b.xlm).is_ok(),
        "âge égal au maximum : accepté"
    );
    b.reflector.regler_prix(
        &AssetM::Other(symbol_short!("XLM")),
        &17_000_000_000_000,
        &(T0 - 901),
    );
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixPerimeReflector);
}

#[test]
fn redstone_perime_refuse() {
    let b = banc();
    b.redstone
        .regler_prix(&AssetM::Stellar(b.xlm.clone()), &17_020_000, &(T0 - 46_801));
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixPerimeRedstone);
}

#[test]
fn horodatage_futur_refuse_au_dela_de_la_tolerance() {
    let b = banc();
    b.redstone.regler_prix(
        &AssetM::Stellar(b.xlm.clone()),
        &17_020_000,
        &(T0 + TOLERANCE_FUTUR_S),
    );
    assert!(b.oracle.try_price(&b.xlm).is_ok());
    b.redstone.regler_prix(
        &AssetM::Stellar(b.xlm.clone()),
        &17_020_000,
        &(T0 + TOLERANCE_FUTUR_S + 1),
    );
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::HorodatageFutur);
}

#[test]
fn le_temps_qui_passe_rend_le_prix_perime() {
    let b = banc();
    assert!(b.oracle.try_price(&b.xlm).is_ok());
    b.env.ledger().set_timestamp(T0 + 1_000);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixPerimeReflector);
}

// ----- Divergence guard -----

#[test]
fn ecart_trop_grand_refuse_et_borne_exacte_acceptee() {
    let b = banc();
    // 2% of 0.17 = 0.0034: 0.1734 sits exactly on the bound.
    b.redstone
        .regler_prix(&AssetM::Stellar(b.xlm.clone()), &17_340_000, &T0);
    assert!(b.oracle.try_price(&b.xlm).is_ok());
    b.redstone
        .regler_prix(&AssetM::Stellar(b.xlm.clone()), &17_340_001, &T0);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::EcartTropGrand);
    // The other way round: the bound is measured on the smaller price.
    b.redstone
        .regler_prix(&AssetM::Stellar(b.xlm.clone()), &16_000_000, &T0);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::EcartTropGrand);
}

// ----- Missing sources, failing sources, invalid prices -----

#[test]
fn prix_absent_sur_chaque_source() {
    let b = banc();
    b.redstone.retirer_prix(&AssetM::Stellar(b.xlm.clone()));
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixAbsentRedstone);
    b.reflector
        .retirer_prix(&AssetM::Other(symbol_short!("XLM")));
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixAbsentReflector);
}

#[test]
fn source_en_panne_donne_un_code_nomme() {
    let b = banc();
    b.redstone.regler_panne(&true);
    assert_eq!(
        err(b.oracle.try_price(&b.xlm)),
        Erreur::SourceRedstoneEnErreur
    );
    b.reflector.regler_panne(&true);
    assert_eq!(
        err(b.oracle.try_price(&b.xlm)),
        Erreur::SourceReflectorEnErreur
    );
}

#[test]
fn prix_nul_ou_negatif_refuse() {
    let b = banc();
    b.reflector
        .regler_prix(&AssetM::Other(symbol_short!("XLM")), &0, &T0);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixInvalide);
    b.reflector
        .regler_prix(&AssetM::Other(symbol_short!("XLM")), &-5, &T0);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::PrixInvalide);
}

#[test]
fn actif_inconnu_refuse() {
    let b = banc();
    let autre = Address::generate(&b.env);
    assert_eq!(err(b.oracle.try_price(&autre)), Erreur::ActifInconnu);
}

#[test]
fn source_avec_trop_de_decimales_refusee() {
    let b = banc();
    b.redstone.regler_decimales(&31);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::DecimalesInvalides);
}

// ----- Single-source mode (kept alternative) -----

#[test]
fn mode_source_unique_explicite() {
    let b = banc();
    let eurc = Address::generate(&b.env);
    b.reflector.regler_prix(
        &AssetM::Other(symbol_short!("EURC")),
        &116_000_000_000_000,
        &(T0 - 50),
    );
    b.env.mock_all_auths();
    b.oracle.set_flux(
        &eurc,
        &FluxActif {
            reflector: Source {
                contrat: b.reflector.address.clone(),
                actif: AssetI::Other(symbol_short!("EURC")),
            },
            redstone: SourceRedstone::Aucune,
        },
    );
    let l = b.oracle.lecture(&eurc);
    assert_eq!(
        (l.prix, l.horodatage, l.sources),
        (116_000_000_000_000, T0 - 50, 1)
    );
    assert_eq!((l.prix_redstone, l.horodatage_redstone), (0, 0));
}

// ----- Pause -----

#[test]
fn pause_bloque_puis_libere() {
    let b = banc();
    b.env.mock_all_auths();
    b.oracle.set_pause(&true);
    assert!(b.oracle.en_pause());
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::EnPause);
    b.oracle.set_pause(&false);
    assert!(b.oracle.try_price(&b.xlm).is_ok());
}

// ----- Authorisations -----

#[test]
fn reglages_sans_signature_refuses() {
    let b = banc();
    let f = flux_deux_sources(&b.reflector.address, &b.redstone.address, &b.xlm);
    assert!(b.oracle.try_set_flux(&b.xlm, &f).is_err());
    assert!(b.oracle.try_retirer_flux(&b.xlm).is_err());
    assert!(b.oracle.try_set_parametres(&params()).is_err());
    assert!(b.oracle.try_set_pause(&true).is_err());
    assert!(b
        .oracle
        .try_proposer_admin(&Address::generate(&b.env))
        .is_err());
    assert!(b
        .oracle
        .try_upgrade(&soroban_sdk::BytesN::from_array(&b.env, &[0u8; 32]))
        .is_err());
    // Nothing changed.
    assert!(!b.oracle.en_pause());
    assert!(b.oracle.flux(&b.xlm).is_some());
}

#[test]
fn signature_d_un_tiers_refusee_signature_admin_acceptee() {
    let b = banc();
    let tiers = Address::generate(&b.env);
    let invocation = MockAuthInvoke {
        contract: &b.oracle.address,
        fn_name: "set_pause",
        args: (true,).into_val(&b.env),
        sub_invokes: &[],
    };
    b.env.mock_auths(&[MockAuth {
        address: &tiers,
        invoke: &invocation,
    }]);
    assert!(b.oracle.try_set_pause(&true).is_err());
    b.env.mock_auths(&[MockAuth {
        address: &b.admin,
        invoke: &invocation,
    }]);
    b.oracle.set_pause(&true);
    assert!(b.oracle.en_pause());
}

#[test]
fn changement_d_admin_en_deux_temps() {
    let b = banc();
    let nouvel = Address::generate(&b.env);
    b.env.mock_all_auths();
    b.oracle.proposer_admin(&nouvel);
    assert_eq!(
        b.oracle.admin(),
        b.admin,
        "pas de changement avant acceptation"
    );
    b.env.set_auths(&[]);
    assert!(
        b.oracle.try_accepter_admin().is_err(),
        "l'acceptation exige la signature du nouvel admin"
    );
    b.env.mock_auths(&[MockAuth {
        address: &nouvel,
        invoke: &MockAuthInvoke {
            contract: &b.oracle.address,
            fn_name: "accepter_admin",
            args: ().into_val(&b.env),
            sub_invokes: &[],
        },
    }]);
    b.oracle.accepter_admin();
    assert_eq!(b.oracle.admin(), nouvel);
    // The former admin no longer has control.
    b.env.mock_auths(&[MockAuth {
        address: &b.admin,
        invoke: &MockAuthInvoke {
            contract: &b.oracle.address,
            fn_name: "set_pause",
            args: (true,).into_val(&b.env),
            sub_invokes: &[],
        },
    }]);
    assert!(b.oracle.try_set_pause(&true).is_err());
}

#[test]
fn accepter_sans_proposition_refuse() {
    let b = banc();
    b.env.mock_all_auths();
    assert_eq!(
        err(b.oracle.try_accepter_admin()),
        Erreur::AucunAdminPropose
    );
}

// ----- Parameters -----

#[test]
fn parametres_invalides_refuses() {
    let b = banc();
    b.env.mock_all_auths();
    let mut p = params();
    p.ecart_max_bps = 0;
    assert_eq!(
        err(b.oracle.try_set_parametres(&p)),
        Erreur::ParametresInvalides
    );
    let mut p = params();
    p.ecart_max_bps = ECART_PLAFOND_BPS + 1;
    assert_eq!(
        err(b.oracle.try_set_parametres(&p)),
        Erreur::ParametresInvalides
    );
    let mut p = params();
    p.age_max_reflector_s = 0;
    assert_eq!(
        err(b.oracle.try_set_parametres(&p)),
        Erreur::ParametresInvalides
    );
    let mut p = params();
    p.age_max_redstone_s = AGE_MAX_PLAFOND_S + 1;
    assert_eq!(
        err(b.oracle.try_set_parametres(&p)),
        Erreur::ParametresInvalides
    );
    let mut p = params();
    p.decimales = DECIMALES_PLAFOND + 1;
    assert_eq!(
        err(b.oracle.try_set_parametres(&p)),
        Erreur::ParametresInvalides
    );
    assert_eq!(b.oracle.parametres(), params());
}

#[test]
#[should_panic]
fn constructeur_refuse_des_parametres_invalides() {
    let env = Env::default();
    let mut p = params();
    p.ecart_max_bps = 0;
    env.register(OracleMediane, (Address::generate(&env), p));
}

#[test]
fn retirer_un_flux() {
    let b = banc();
    b.env.mock_all_auths();
    b.oracle.retirer_flux(&b.xlm);
    assert_eq!(err(b.oracle.try_price(&b.xlm)), Erreur::ActifInconnu);
}

// ----- Pure arithmetic: rounding and overflows -----

#[test]
fn arrondis_et_bornes_arithmetiques() {
    assert_eq!(mediane_de_deux(3, 4), Ok(3), "moyenne arrondie vers le bas");
    assert_eq!(mediane_de_deux(i128::MAX, 1), Err(Erreur::Debordement));
    assert_eq!(
        normaliser(123_456_789, 8, 4),
        Ok(12_345),
        "division vers le bas"
    );
    assert_eq!(
        normaliser(5, 8, 0),
        Err(Erreur::PrixInvalide),
        "jamais de prix arrondi à zéro"
    );
    assert_eq!(normaliser(1, 0, 18), Ok(1_000_000_000_000_000_000));
    assert_eq!(normaliser(i128::MAX / 10, 0, 18), Err(Erreur::Debordement));
    assert_eq!(normaliser(1, 31, 14), Err(Erreur::DecimalesInvalides));
    assert_eq!(ecart_depasse(10_000, 10_200, 200), Ok(false));
    assert_eq!(ecart_depasse(10_000, 10_201, 200), Ok(true));
    assert_eq!(ecart_depasse(i128::MAX, 1, 200), Err(Erreur::Debordement));
}

// ----- Storage rent (review of 21 November 2026) -----

#[test]
fn la_lecture_ne_prolonge_rien_et_prolonger_porte_a_la_cible() {
    use soroban_sdk::testutils::storage::{Instance as _, Persistent as _};
    let b = banc();
    let e = &b.env;
    let ttl_instance = || e.as_contract(&b.oracle.address, || e.storage().instance().get_ttl());
    let ttl_flux = || {
        e.as_contract(&b.oracle.address, || {
            e.storage().persistent().get_ttl(&Cle::Flux(b.xlm.clone()))
        })
    };
    assert_eq!(ttl_instance(), TTL_CIBLE);
    assert_eq!(ttl_flux(), TTL_CIBLE);
    // 24 days later: 6 days remain, below the 7-day threshold (the previous code would have extended on read).
    let avance = 24 * JOUR_LEDGERS;
    e.ledger()
        .set_sequence_number(e.ledger().sequence() + avance);
    // The source mocks stay readable (automatic restoration in the test bench, as on the network).
    let (i0, f0) = (ttl_instance(), ttl_flux());
    assert!(i0 < TTL_SEUIL && f0 < TTL_SEUIL);
    let _ = b.oracle.try_price(&b.xlm);
    let _ = b.oracle.try_lecture(&b.xlm);
    assert_eq!(
        (ttl_instance(), ttl_flux()),
        (i0, f0),
        "un lecteur ne paie jamais le loyer"
    );
    // `prolonger` (extend): no signature needed, unknown asset ignored.
    let inconnu = Address::generate(e);
    assert_eq!(
        b.oracle
            .prolonger(&soroban_sdk::vec![e, b.xlm.clone(), inconnu]),
        1
    );
    assert_eq!((ttl_instance(), ttl_flux()), (TTL_CIBLE, TTL_CIBLE));
}
