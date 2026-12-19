//! Properties 6 and 8 (pre-audit invariants, 22 November 2026), against the **real** DeFindex vault
//! (testnet wasm f345228d, crate `defindex-bench`): the guard holds the RebalanceManager role, only
//! the operator can trigger it, and neither the 24 h volume cap nor the delay between rebalances can
//! be bypassed by splitting a swap or by spreading it over time.
//! Oracle: a mock of the oracle-median interface (settable prices). Router: a Soroswap mock trading
//! at the oracle price (a swap neither creates nor destroys value here).
extern crate std;

use super::*;
use defindex_bench::{actif_seul, creer_vault, ErreurVault, Roles, VaultReelClient};
use mocks::oracle_mediane::{MaquetteOracleMediane, MaquetteOracleMedianeClient};
use mocks::paire::MaquettePaire;
use mocks::routeur::{MaquetteRouteur, MaquetteRouteurClient};
use proptest::prelude::*;
use proptest::test_runner::Config;
use soroban_sdk::{
    testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
    token::StellarAssetClient,
    vec, Address, Env, IntoVal, Vec,
};

const T0: u64 = 1_800_000_000;
const U: i128 = 10_000_000;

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

struct Banc<'a> {
    env: Env,
    operateur: Address,
    a: Address,
    b: Address,
    vault: VaultReelClient<'a>,
    garde: GardeRebalanceClient<'a>,
    manager: Address,
    routeur: MaquetteRouteurClient<'a>,
}

/// Real vault [a, b] seeded with (`ra`, `rb`), oracle prices `pa`, `pb` (14 decimals), router at the
/// oracle price (`num`/`den` = pa/pb), guard as RebalanceManager, 1% slippage.
fn banc<'a>(ra: i128, rb: i128, pa: i128, pb: i128) -> Banc<'a> {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let a = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let b = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let oracle = MaquetteOracleMedianeClient::new(&env, &env.register(MaquetteOracleMediane, ()));
    oracle.regler_prix(&a, &pa, &(T0 - 60));
    oracle.regler_prix(&b, &pb, &(T0 - 60));
    let paire = env.register(MaquettePaire, ());
    let routeur =
        MaquetteRouteurClient::new(&env, &env.register(MaquetteRouteur, (paire.clone(),)));
    routeur.regler_taux(&a, &b, &pa, &pb);
    routeur.regler_taux(&b, &a, &pb, &pa);
    for j in [&a, &b] {
        StellarAssetClient::new(&env, j).mint(&paire, &i128::MAX.wrapping_div(4));
    }
    let admin = Address::generate(&env);
    let operateur = Address::generate(&env);
    let garde = GardeRebalanceClient::new(
        &env,
        &env.register(
            GardeRebalance,
            (admin, operateur.clone(), oracle.address.clone(), 100u32),
        ),
    );
    let manager = Address::generate(&env);
    let roles = Roles {
        urgence: manager.clone(),
        frais: manager.clone(),
        manager: manager.clone(),
        rebalance: garde.address.clone(),
    };
    let vault = VaultReelClient::new(
        &env,
        &creer_vault(
            &env,
            vec![&env, actif_seul(&env, &a), actif_seul(&env, &b)],
            &roles,
            &routeur.address,
            0,
            &Address::generate(&env),
        ),
    );
    let olta = Address::generate(&env);
    StellarAssetClient::new(&env, &a).mint(&olta, &ra);
    StellarAssetClient::new(&env, &b).mint(&olta, &rb);
    vault.deposit(&vec![&env, ra, rb], &vec![&env, 0, 0], &olta, &false);
    env.set_auths(&[]);
    env.cost_estimate().budget().reset_unlimited();
    Banc {
        env,
        operateur,
        a,
        b,
        vault,
        garde,
        manager,
        routeur,
    }
}

fn vente(b: &Banc, montants: &[i128]) -> Vec<Instruction> {
    echange(b, &b.a, &b.b, montants)
}

fn echange(b: &Banc, de: &Address, vers: &Address, montants: &[i128]) -> Vec<Instruction> {
    let mut r = Vec::new(&b.env);
    for m in montants {
        r.push_back(Instruction::SwapExactIn(
            de.clone(),
            vers.clone(),
            *m,
            0,
            b.env.ledger().timestamp() + 300,
        ));
    }
    r
}

/// Swap in the direction that sells the vault's most abundant asset (to chain swaps without draining it).
fn vers_l_equilibre(b: &Banc, m: i128) -> Vec<Instruction> {
    let f = b.vault.fetch_total_managed_funds();
    if f.get(0).unwrap().total_amount >= f.get(1).unwrap().total_amount {
        echange(b, &b.a, &b.b, &[m])
    } else {
        echange(b, &b.b, &b.a, &[m])
    }
}

fn signer(b: &Banc, qui: &Address, ins: &Vec<Instruction>) {
    b.env.mock_auths(&[MockAuth {
        address: qui,
        invoke: &MockAuthInvoke {
            contract: &b.garde.address,
            fn_name: "rebalancer",
            args: (b.vault.address.clone(), ins.clone()).into_val(&b.env),
            sub_invokes: &[],
        },
    }]);
}

fn consomme(b: &Banc) -> i128 {
    b.garde
        .suivi(&b.vault.address)
        .map(|s| s.consomme_bps)
        .unwrap_or(0)
}

// ----- Property 6, guard side -----

#[test]
fn p6_seul_l_operateur_declenche_et_la_garde_tient_le_role_sans_humain() {
    let b = banc(
        1_000 * U,
        1_000 * U,
        100_000_000_000_000,
        100_000_000_000_000,
    );
    let ins = vente(&b, &[U]);
    for qui in [Address::generate(&b.env), b.manager.clone()] {
        signer(&b, &qui, &ins);
        assert!(
            b.garde.try_rebalancer(&b.vault.address, &ins).is_err(),
            "rebalancer sans l'opérateur"
        );
    }
    signer(&b, &b.operateur, &ins);
    let envoyees = b.garde.rebalancer(&b.vault.address, &ins);
    // Floor raised to 99% of the oracle: 1 U of a is worth 1 U of b.
    assert_eq!(
        envoyees,
        vec![
            &b.env,
            Instruction::SwapExactIn(b.a.clone(), b.b.clone(), U, 99 * U / 100, T0 + 300)
        ]
    );
    // The real vault rejects a direct call from the operator (it does not hold the role).
    let direct = VaultReelClient::new(&b.env, &b.vault.address);
    b.env.mock_all_auths();
    assert_eq!(
        match direct.try_rebalance(&b.operateur, &ins) {
            Err(Ok(e)) => Some(e),
            _ => None,
        },
        Some(ErreurVault::Unauthorized)
    );
}

#[test]
fn le_vrai_vault_refuse_un_echange_sous_le_plancher_de_la_garde() {
    let b = banc(
        1_000 * U,
        1_000 * U,
        100_000_000_000_000,
        100_000_000_000_000,
    );
    // The pool pays 2% below the oracle: the 1% floor makes the vault reject the swap (201).
    b.routeur.regler_taux(&b.a, &b.b, &98, &100);
    let ins = vente(&b, &[10 * U]);
    let avant = b.vault.fetch_total_managed_funds();
    signer(&b, &b.operateur, &ins);
    assert!(b.garde.try_rebalancer(&b.vault.address, &ins).is_err());
    assert_eq!(b.vault.fetch_total_managed_funds(), avant);
}

// ----- Property 8: splitting bypasses neither the cap nor the delay -----

proptest! {
    #![proptest_config(config(64))]

    /// A swap of X in one instruction, or in k instructions summing to X in the same call:
    /// the volume counted for the split version is never lower.
    #[test]
    fn p8_fractionner_dans_un_appel_ne_reduit_pas_le_volume(
        reserve in prop_oneof![1_000i128..1_000_000, 1_000_000i128..1_000_000_000_000],
        prix_a in prop_oneof![1_000i128..20_000, 20_000i128..1_000_000_000, 1_000_000_000i128..1_000_000_000_000_000],
        parts_par_million in proptest::collection::vec(1i128..25_000, 2..10),
    ) {
        // Pieces in millionths of the reserve: at most 22.5% of the vault, below the 25% cap.
        let morceaux: std::vec::Vec<i128> = parts_par_million.iter().map(|p| (reserve * p / 1_000_000).max(1)).collect();
        let total: i128 = morceaux.iter().sum();
        let un = banc(reserve, reserve, prix_a, prix_a);
        let ins = vente(&un, &[total]);
        signer(&un, &un.operateur, &ins);
        let r1 = un.garde.try_rebalancer(&un.vault.address, &ins);
        let frac = banc(reserve, reserve, prix_a, prix_a);
        let ins = vente(&frac, &morceaux);
        signer(&frac, &frac.operateur, &ins);
        let r2 = frac.garde.try_rebalancer(&frac.vault.address, &ins);
        if r1.is_ok() && r2.is_ok() {
            prop_assert!(consomme(&frac) >= consomme(&un), "fractionné {} < en un {} ({morceaux:?})", consomme(&frac), consomme(&un));
        }
        // A split swap never passes where the single swap is rejected for volume.
        if let Err(Ok(Erreur::VolumeDepasse)) = r1 {
            prop_assert!(r2.is_err());
        }
    }

    /// Over time: a series of swap attempts at random instants. The delay always separates two
    /// accepted rebalances, and cumulative volume never exceeds what the bucket allows:
    /// cap + cap × (elapsed time / 24 h). Over any sliding 24 h window: at most 2 × cap.
    #[test]
    fn p8_etaler_dans_le_temps_ne_contourne_rien(
        tentatives in proptest::collection::vec((0u64..30 * 3_600, 1u32..=3_000), 1..30),
    ) {
        let b = banc(10_000 * U, 10_000 * U, 100_000_000_000_000, 100_000_000_000_000);
        let max = b.garde.volume_max_bps() as i128;
        let delai = b.garde.delai_min_s();
        let mut t = T0;
        let mut acceptes: std::vec::Vec<(u64, i128)> = std::vec::Vec::new();
        for (dt, bps_vise) in tentatives {
            t += dt;
            b.env.ledger().set_timestamp(t);
            let fonds = b.vault.fetch_total_managed_funds();
            let valeur: i128 = fonds.iter().map(|f| f.total_amount).sum();
            let plus_abondant = fonds.iter().map(|f| f.total_amount).max().unwrap();
            let m = (valeur * bps_vise as i128 / 10_000).min(plus_abondant / 2);
            if m <= 0 {
                continue;
            }
            let ins = vers_l_equilibre(&b, m);
            signer(&b, &b.operateur, &ins);
            if b.garde.try_rebalancer(&b.vault.address, &ins).is_ok() {
                let bps = (m * 10_000 + valeur - 1) / valeur;
                acceptes.push((t, bps));
            }
        }
        let t0 = acceptes.first().map(|x| x.0).unwrap_or(T0);
        let mut cumul = 0i128;
        for (i, &(ti, bi)) in acceptes.iter().enumerate() {
            if i > 0 {
                prop_assert!(ti >= acceptes[i - 1].0 + delai, "délai contourné : {acceptes:?}");
            }
            cumul += bi;
            let permis = max + max * (ti - t0) as i128 / FENETRE_VOLUME_S as i128 + i as i128 + 1;
            prop_assert!(cumul <= permis, "volume cumulé {cumul} > {permis} : {acceptes:?}");
            let fenetre: i128 = acceptes.iter().filter(|(tj, _)| *tj + FENETRE_VOLUME_S > ti && *tj <= ti).map(|x| x.1).sum();
            prop_assert!(fenetre <= 2 * max, "fenêtre de 24 h à {fenetre} points : {acceptes:?}");
        }
    }
}

/// Shrunk case found by the property above before the fix, kept as is: two assets at $10^-8 per
/// whole token (price 1,000,000 with 14 decimals), swap of 9 units. Its oracle value rounded to
/// zero: neither cap nor delay was counted, and the operator could chain rebalances without end.
/// After the fix (value rounded up), it consumes the delay.
#[test]
fn p8_un_echange_de_valeur_arrondie_a_zero_consomme_le_delai() {
    let b = banc(1_000_000, 1_000_000, 1_000_000, 1_000_000);
    let ins = vente(&b, &[9]);
    signer(&b, &b.operateur, &ins);
    b.garde.rebalancer(&b.vault.address, &ins);
    assert!(
        consomme(&b) >= 1,
        "un échange doit compter au moins un point de base"
    );
    signer(&b, &b.operateur, &ins);
    assert_eq!(
        match b.garde.try_rebalancer(&b.vault.address, &ins) {
            Err(Ok(e)) => Some(e),
            _ => None,
        },
        Some(Erreur::DelaiNonEcoule)
    );
}

/// Measurement: maximum volume accepted over 48 h for an operator key that tries as fast as possible
/// (one attempt per delay, each time everything the bucket allows), default settings.
#[test]
fn mesure_volume_maximal_sur_48_h() {
    let b = banc(
        10_000 * U,
        10_000 * U,
        100_000_000_000_000,
        100_000_000_000_000,
    );
    let mut t = T0;
    let mut cumul_24 = 0i128;
    let mut cumul_48 = 0i128;
    while t < T0 + 2 * FENETRE_VOLUME_S {
        b.env.ledger().set_timestamp(t);
        let fonds = b.vault.fetch_total_managed_funds();
        let valeur: i128 = fonds.iter().map(|f| f.total_amount).sum();
        let dispo = b.garde.volume_disponible_bps(&b.vault.address);
        let m = valeur * dispo / 10_000 * 999 / 1_000;
        if m > 0 {
            let ins = vers_l_equilibre(&b, m);
            signer(&b, &b.operateur, &ins);
            if b.garde.try_rebalancer(&b.vault.address, &ins).is_ok() {
                let bps = (m * 10_000 + valeur - 1) / valeur;
                if t < T0 + FENETRE_VOLUME_S {
                    cumul_24 += bps;
                }
                cumul_48 += bps;
            }
        }
        t += b.garde.delai_min_s();
    }
    std::println!("volume accepté : {cumul_24} points sur les premières 24 h, {cumul_48} sur 48 h (plafond 2 500 par 24 h)");
    assert!(cumul_24 <= 2 * 2_500 && cumul_48 <= 3 * 2_500);
}
