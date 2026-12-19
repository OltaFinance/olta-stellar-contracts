//! Tests for rebalance-guard: an oracle-median mock (same `price` interface), a DeFindex vault mock
//! and a Soroswap router mock. The real guard + oracle-median pair is exercised on testnet: on
//! Windows, the oracle-median contract cannot be taken as a test dependency (DLL with more than
//! 65,535 exports).
extern crate std;

use super::*;
use mocks::oracle_mediane::{MaquetteOracleMediane, MaquetteOracleMedianeClient};
use mocks::paire::MaquettePaire;
use mocks::routeur::{MaquetteRouteur, MaquetteRouteurClient};
use mocks::vault::{Instruction as InstructionM, MaquetteVault, MaquetteVaultClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    vec, Address, Env, IntoVal, Symbol, Vec,
};

const T0: u64 = 1_800_000_000;
const U: i128 = 10_000_000;
const ECH: u64 = T0 + 300;

struct Banc<'a> {
    env: Env,
    admin: Address,
    operateur: Address,
    manager: Address,
    xlm: Address,
    usdc: Address,
    oracle: MaquetteOracleMedianeClient<'a>,
    routeur: MaquetteRouteurClient<'a>,
    vault: MaquetteVaultClient<'a>,
    garde: GardeRebalanceClient<'a>,
}

fn jeton(env: &Env) -> Address {
    env.register_stellar_asset_contract_v2(Address::generate(env))
        .address()
}

fn solde(env: &Env, j: &Address, a: &Address) -> i128 {
    TokenClient::new(env, j).balance(a)
}

/// XLM at $0.20 and USDC at $1 on both sources; XLM/USDC pool at the same price; 1% slippage.
fn banc<'a>() -> Banc<'a> {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let operateur = Address::generate(&env);
    let manager = Address::generate(&env);
    let (xlm, usdc) = (jeton(&env), jeton(&env));

    // Median prices with 14 decimals: XLM $0.20, USDC $1.
    let oracle = MaquetteOracleMedianeClient::new(&env, &env.register(MaquetteOracleMediane, ()));
    oracle.regler_prix(&xlm, &20_000_000_000_000, &(T0 - 600));
    oracle.regler_prix(&usdc, &100_000_000_000_000, &(T0 - 600));

    let paire = env.register(MaquettePaire, ());
    let routeur =
        MaquetteRouteurClient::new(&env, &env.register(MaquetteRouteur, (paire.clone(),)));
    routeur.regler_taux(&xlm, &usdc, &1, &5);
    routeur.regler_taux(&usdc, &xlm, &5, &1);
    StellarAssetClient::new(&env, &xlm).mint(&paire, &(1_000_000 * U));
    StellarAssetClient::new(&env, &usdc).mint(&paire, &(1_000_000 * U));

    // Vault created with the Manager as RebalanceManager, then the Manager hands the role to the guard.
    let vault = MaquetteVaultClient::new(
        &env,
        &env.register(
            MaquetteVault,
            (
                vec![&env, xlm.clone(), usdc.clone()],
                routeur.address.clone(),
                manager.clone(),
                manager.clone(),
            ),
        ),
    );
    let fondateur = Address::generate(&env);
    StellarAssetClient::new(&env, &xlm).mint(&fondateur, &(5_000 * U));
    StellarAssetClient::new(&env, &usdc).mint(&fondateur, &(1_000 * U));
    vault.deposit(
        &vec![&env, 5_000 * U, 1_000 * U],
        &vec![&env, 0, 0],
        &fondateur,
        &false,
    );

    let garde = GardeRebalanceClient::new(
        &env,
        &env.register(
            GardeRebalance,
            (
                admin.clone(),
                operateur.clone(),
                oracle.address.clone(),
                100u32,
            ),
        ),
    );
    vault.set_rebalance_manager(&garde.address);
    env.set_auths(&[]);
    env.cost_estimate().budget().reset_unlimited();
    Banc {
        env,
        admin,
        operateur,
        manager,
        xlm,
        usdc,
        oracle,
        routeur,
        vault,
        garde,
    }
}

fn signer_operateur(b: &Banc, instructions: &Vec<Instruction>) {
    b.env.mock_auths(&[MockAuth {
        address: &b.operateur,
        invoke: &MockAuthInvoke {
            contract: &b.garde.address,
            fn_name: "rebalancer",
            args: (b.vault.address.clone(), instructions.clone()).into_val(&b.env),
            sub_invokes: &[],
        },
    }]);
}

fn soldes_vault(b: &Banc) -> (i128, i128) {
    (
        solde(&b.env, &b.xlm, &b.vault.address),
        solde(&b.env, &b.usdc, &b.vault.address),
    )
}

fn err<T, C>(r: Result<T, Result<Erreur, C>>) -> Erreur {
    match r {
        Err(Ok(e)) => e,
        Ok(_) => panic!("erreur de contrat attendue, l'appel a réussi"),
        Err(Err(_)) => panic!("erreur de contrat attendue, erreur d'hôte reçue"),
    }
}

fn vente_xlm(b: &Banc, montant: i128, min: i128) -> Vec<Instruction> {
    vec![
        &b.env,
        Instruction::SwapExactIn(b.xlm.clone(), b.usdc.clone(), montant, min, ECH),
    ]
}

// ----- Nominal path -----

#[test]
fn le_plancher_oracle_releve_un_minimum_trop_bas() {
    let b = banc();
    let ins = vente_xlm(&b, 500 * U, 0);
    // 500 XLM × $0.20 = 100 USDC; minus 1% = 99 USDC.
    assert_eq!(b.garde.apercu(&ins), vente_xlm(&b, 500 * U, 99 * U));
    signer_operateur(&b, &ins);
    let envoyees = b.garde.rebalancer(&b.vault.address, &ins);
    assert_eq!(envoyees, vente_xlm(&b, 500 * U, 99 * U));
    assert_eq!(soldes_vault(&b), (4_500 * U, 1_100 * U));
}

#[test]
fn un_minimum_plus_strict_que_l_oracle_est_garde() {
    let b = banc();
    let ins = vente_xlm(&b, 500 * U, 995 * U / 10);
    assert_eq!(b.garde.apercu(&ins), ins);
}

#[test]
fn swap_sous_le_plancher_refuse_et_rien_ne_bouge() {
    let b = banc();
    // Pool moved: 0.19 instead of 0.20, so 95 USDC for 500 XLM, below the floor of 99.
    b.routeur.regler_taux(&b.xlm, &b.usdc, &19, &100);
    let avant = soldes_vault(&b);
    let ins = vente_xlm(&b, 500 * U, 0);
    signer_operateur(&b, &ins);
    assert!(b.garde.try_rebalancer(&b.vault.address, &ins).is_err());
    assert_eq!(soldes_vault(&b), avant);
}

#[test]
fn swap_exact_out_entree_maximale_plafonnee() {
    let b = banc();
    // 100 USDC are worth 500 XLM; plus 1%: 505 XLM at most.
    let ins = vec![
        &b.env,
        Instruction::SwapExactOut(b.xlm.clone(), b.usdc.clone(), 100 * U, 10_000 * U, ECH),
    ];
    let attendu = vec![
        &b.env,
        Instruction::SwapExactOut(b.xlm.clone(), b.usdc.clone(), 100 * U, 505 * U, ECH),
    ];
    assert_eq!(b.garde.apercu(&ins), attendu);
    signer_operateur(&b, &ins);
    b.garde.rebalancer(&b.vault.address, &ins);
    assert_eq!(soldes_vault(&b), (4_500 * U, 1_100 * U));

    // Pool moved: 526.3 XLM would be needed, above the ceiling of 505.
    b.routeur.regler_taux(&b.xlm, &b.usdc, &19, &100);
    let avant = soldes_vault(&b);
    signer_operateur(&b, &ins);
    assert!(b.garde.try_rebalancer(&b.vault.address, &ins).is_err());
    assert_eq!(soldes_vault(&b), avant);
}

#[test]
fn unwind_et_invest_passent_sans_prix() {
    let b = banc();
    let strat = Address::generate(&b.env);
    let ins = vec![
        &b.env,
        Instruction::Unwind(strat.clone(), 5),
        Instruction::Invest(strat, 5),
    ];
    assert_eq!(b.garde.apercu(&ins), ins);
    // The test vault has no strategy: the vault rejects (StrategyNotFound), not the guard.
    signer_operateur(&b, &ins);
    assert!(b.garde.try_rebalancer(&b.vault.address, &ins).is_err());
}

// ----- Oracle -----

#[test]
fn oracle_qui_refuse_bloque_le_rebalance() {
    let b = banc();
    let ins = vente_xlm(&b, 500 * U, 0);
    // Stale price (oracle-median code 7), then divergence between sources (code 10).
    for code in [7u32, 10] {
        b.oracle.regler_refus(&Some(code));
        assert_eq!(err(b.garde.try_apercu(&ins)), Erreur::OracleIndisponible);
    }
    let avant = soldes_vault(&b);
    signer_operateur(&b, &ins);
    assert_eq!(
        err(b.garde.try_rebalancer(&b.vault.address, &ins)),
        Erreur::OracleIndisponible
    );
    assert_eq!(soldes_vault(&b), avant);
    // Token with no feed in the oracle.
    b.oracle.regler_refus(&None);
    let inconnu = jeton(&b.env);
    let ins = vec![
        &b.env,
        Instruction::SwapExactIn(b.xlm.clone(), inconnu, 5 * U, 0, ECH),
    ];
    assert_eq!(err(b.garde.try_apercu(&ins)), Erreur::OracleIndisponible);
}

#[test]
fn prix_nul_de_l_oracle_refuse() {
    let b = banc();
    b.oracle.regler_prix(&b.usdc, &0, &T0);
    assert_eq!(
        err(b.garde.try_apercu(&vente_xlm(&b, 500 * U, 0))),
        Erreur::OracleIndisponible
    );
}

// ----- Authorisations and roles -----

#[test]
fn seul_l_operateur_peut_rebalancer() {
    let b = banc();
    let ins = vente_xlm(&b, 500 * U, 0);
    let avant = soldes_vault(&b);
    assert!(
        b.garde.try_rebalancer(&b.vault.address, &ins).is_err(),
        "sans signature"
    );
    for intrus in [b.admin.clone(), Address::generate(&b.env)] {
        b.env.mock_auths(&[MockAuth {
            address: &intrus,
            invoke: &MockAuthInvoke {
                contract: &b.garde.address,
                fn_name: "rebalancer",
                args: (b.vault.address.clone(), ins.clone()).into_val(&b.env),
                sub_invokes: &[],
            },
        }]);
        assert!(b.garde.try_rebalancer(&b.vault.address, &ins).is_err());
    }
    assert_eq!(soldes_vault(&b), avant);
}

#[test]
fn garde_sans_le_role_refusee_par_le_vault() {
    let b = banc();
    b.env.mock_all_auths();
    b.vault.set_rebalance_manager(&Address::generate(&b.env));
    b.env.set_auths(&[]);
    let ins = vente_xlm(&b, 500 * U, 0);
    signer_operateur(&b, &ins);
    assert!(b.garde.try_rebalancer(&b.vault.address, &ins).is_err());
}

#[test]
fn le_contrat_garde_tient_le_role_sans_signature_humaine() {
    // Only the operator signs: the vault's `require_auth` on the guard is satisfied because the
    // guard is the direct caller (proof that a contract can hold the RebalanceManager role).
    let b = banc();
    assert_eq!(b.vault.get_rebalance_manager(), b.garde.address);
    let ins = vente_xlm(&b, 10 * U, 0);
    signer_operateur(&b, &ins);
    b.garde.rebalancer(&b.vault.address, &ins);
    assert_eq!(soldes_vault(&b), (4_990 * U, 1_002 * U));
}

#[test]
fn limite_connue_le_manager_contourne_la_garde() {
    // DeFindex also accepts the Manager in `rebalance`: it can swap with a zero minimum.
    let b = banc();
    b.routeur.regler_taux(&b.xlm, &b.usdc, &10, &100);
    let ins = vec![
        &b.env,
        InstructionM::SwapExactIn(b.xlm.clone(), b.usdc.clone(), 500 * U, 0, ECH),
    ];
    b.env.mock_auths(&[MockAuth {
        address: &b.manager,
        invoke: &MockAuthInvoke {
            contract: &b.vault.address,
            fn_name: "rebalance",
            args: (b.manager.clone(), ins.clone()).into_val(&b.env),
            sub_invokes: &[],
        },
    }]);
    b.vault.rebalance(&b.manager, &ins);
    assert_eq!(
        soldes_vault(&b),
        (4_500 * U, 1_050 * U),
        "vendu à moitié prix, sans garde"
    );
}

#[test]
fn administration_sans_signature_refusee() {
    let b = banc();
    let x = Address::generate(&b.env);
    assert!(b.garde.try_set_operateur(&x).is_err());
    assert!(b.garde.try_set_oracle(&x).is_err());
    assert!(b.garde.try_set_glissement(&500).is_err());
    assert!(b.garde.try_set_pause(&true).is_err());
    assert!(b.garde.try_proposer_admin(&x).is_err());
    assert_eq!(b.garde.operateur(), b.operateur);
    assert_eq!(b.garde.glissement_bps(), 100);
    assert!(!b.garde.en_pause());
}

#[test]
fn changement_d_admin_en_deux_temps() {
    let b = banc();
    let nouvel = Address::generate(&b.env);
    b.env.mock_all_auths();
    b.garde.proposer_admin(&nouvel);
    assert_eq!(b.garde.admin(), b.admin);
    b.garde.accepter_admin();
    assert_eq!(b.garde.admin(), nouvel);
    assert_eq!(err(b.garde.try_accepter_admin()), Erreur::AucunAdminPropose);
}

// ----- Input guards -----

#[test]
fn montants_jetons_echeance_et_nombre_d_instructions() {
    let b = banc();
    let e = &b.env;
    assert_eq!(
        err(b.garde.try_apercu(&vente_xlm(&b, 0, 0))),
        Erreur::MontantInvalide
    );
    assert_eq!(
        err(b.garde.try_apercu(&vente_xlm(&b, -5 * U, 0))),
        Erreur::MontantInvalide
    );
    assert_eq!(
        err(b.garde.try_apercu(&vente_xlm(&b, 5 * U, -1))),
        Erreur::MontantInvalide
    );
    let meme = vec![
        e,
        Instruction::SwapExactIn(b.xlm.clone(), b.xlm.clone(), 5 * U, 0, ECH),
    ];
    assert_eq!(err(b.garde.try_apercu(&meme)), Erreur::JetonsIdentiques);
    let expiree = vec![
        e,
        Instruction::SwapExactIn(b.xlm.clone(), b.usdc.clone(), 5 * U, 0, T0),
    ];
    assert_eq!(err(b.garde.try_apercu(&expiree)), Erreur::EcheanceDepassee);
    let vide: Vec<Instruction> = Vec::new(e);
    assert_eq!(err(b.garde.try_apercu(&vide)), Erreur::InstructionsVides);
    let mut trop = Vec::new(e);
    for _ in 0..(MAX_INSTRUCTIONS + 1) {
        trop.push_back(Instruction::SwapExactIn(
            b.xlm.clone(),
            b.usdc.clone(),
            U,
            0,
            ECH,
        ));
    }
    assert_eq!(err(b.garde.try_apercu(&trop)), Erreur::TropDInstructions);
}

#[test]
fn montant_trop_petit_pour_un_plancher_non_nul() {
    let b = banc();
    // 4 raw XLM units are worth 0.8 raw USDC units: floor rounds to 0, rejected.
    assert_eq!(
        err(b.garde.try_apercu(&vente_xlm(&b, 4, 0))),
        Erreur::PlancherNul
    );
    // 10 raw units: 2 × 0.99 = 1.98, rounded down to 1.
    assert_eq!(b.garde.apercu(&vente_xlm(&b, 10, 0)), vente_xlm(&b, 10, 1));
}

#[test]
fn pause_et_glissement() {
    let b = banc();
    b.env.mock_all_auths();
    b.garde.set_pause(&true);
    assert_eq!(
        err(b.garde.try_apercu(&vente_xlm(&b, 500 * U, 0))),
        Erreur::EnPause
    );
    b.garde.set_pause(&false);
    assert_eq!(
        err(b.garde.try_set_glissement(&0)),
        Erreur::ParametresInvalides
    );
    assert_eq!(
        err(b.garde.try_set_glissement(&(GLISSEMENT_PLAFOND_BPS + 1))),
        Erreur::ParametresInvalides
    );
    b.garde.set_glissement(&50);
    assert_eq!(
        b.garde.apercu(&vente_xlm(&b, 500 * U, 0)),
        vente_xlm(&b, 500 * U, 995 * U / 10)
    );
}

#[test]
#[should_panic]
fn constructeur_refuse_un_glissement_nul() {
    let env = Env::default();
    let a = Address::generate(&env);
    env.register(GardeRebalance, (a.clone(), a.clone(), a, 0u32));
}

#[test]
fn les_instructions_ont_le_meme_encodage_que_defindex() {
    // XDR cross-check: the `interfaces` Instruction and the mock's Instruction (written separately)
    // must produce the same Soroban value.
    let b = banc();
    let e = &b.env;
    let a: soroban_sdk::Val =
        Instruction::SwapExactIn(b.xlm.clone(), b.usdc.clone(), 7, 3, ECH).into_val(e);
    let m: soroban_sdk::Val =
        InstructionM::SwapExactIn(b.xlm.clone(), b.usdc.clone(), 7, 3, ECH).into_val(e);
    let va: Vec<soroban_sdk::Val> = soroban_sdk::FromVal::from_val(e, &a);
    let vm: Vec<soroban_sdk::Val> = soroban_sdk::FromVal::from_val(e, &m);
    assert_eq!(va.len(), vm.len());
    let sa: Symbol = soroban_sdk::FromVal::from_val(e, &va.get(0).unwrap());
    assert_eq!(sa, Symbol::new(e, "SwapExactIn"));
    let ra: Instruction = soroban_sdk::FromVal::from_val(e, &m);
    assert_eq!(
        ra,
        Instruction::SwapExactIn(b.xlm.clone(), b.usdc.clone(), 7, 3, ECH)
    );
}

// ----- Volume bound and delay (added after the review of 21 November 2026) -----

fn vente_xlm_ech(b: &Banc, montant: i128, ech: u64) -> Vec<Instruction> {
    vec![
        &b.env,
        Instruction::SwapExactIn(b.xlm.clone(), b.usdc.clone(), montant, 0, ech),
    ]
}

fn rebalancer_signe(b: &Banc, ins: &Vec<Instruction>) -> Result<(), Erreur> {
    signer_operateur(b, ins);
    match b.garde.try_rebalancer(&b.vault.address, ins) {
        Ok(_) => Ok(()),
        Err(Ok(e)) => Err(e),
        Err(Err(_)) => panic!("erreur d'hôte inattendue"),
    }
}

#[test]
fn reglages_par_defaut_du_volume_et_du_delai() {
    let b = banc();
    assert_eq!(b.garde.volume_max_bps(), VOLUME_DEFAUT_BPS);
    assert_eq!(b.garde.delai_min_s(), DELAI_DEFAUT_S);
    assert_eq!(
        b.garde.volume_disponible_bps(&b.vault.address),
        VOLUME_DEFAUT_BPS as i128
    );
    assert_eq!(b.garde.suivi(&b.vault.address), None);
}

#[test]
fn deuxieme_rebalance_refuse_dans_le_delai_puis_permis() {
    let b = banc();
    // Vault: 5,000 XLM × $0.20 + 1,000 USDC = $2,000. 500 XLM = $100 = 500 points.
    rebalancer_signe(&b, &vente_xlm_ech(&b, 500 * U, ECH)).unwrap();
    let s = b.garde.suivi(&b.vault.address).unwrap();
    assert_eq!(s.consomme_bps, 500);
    assert_eq!(s.dernier, T0);
    let avant = soldes_vault(&b);
    b.env.ledger().set_timestamp(T0 + DELAI_DEFAUT_S - 1);
    assert_eq!(
        rebalancer_signe(&b, &vente_xlm_ech(&b, 10 * U, T0 + DELAI_DEFAUT_S + 300)),
        Err(Erreur::DelaiNonEcoule)
    );
    assert_eq!(soldes_vault(&b), avant);
    b.env.ledger().set_timestamp(T0 + DELAI_DEFAUT_S);
    rebalancer_signe(&b, &vente_xlm_ech(&b, 10 * U, T0 + DELAI_DEFAUT_S + 300)).unwrap();
}

#[test]
fn plafond_atteint_puis_libere_par_la_fenetre() {
    let b = banc();
    b.env.mock_all_auths();
    b.garde.set_limites(&1_000, &0);
    b.env.set_auths(&[]);
    // 800 XLM = $160 = 800 points of $2,000 (the pool pays the oracle price: value unchanged).
    rebalancer_signe(&b, &vente_xlm_ech(&b, 800 * U, ECH)).unwrap();
    assert_eq!(b.garde.volume_disponible_bps(&b.vault.address), 200);
    // 300 XLM = 300 points: 1,100 > 1,000, rejected, nothing moves.
    let avant = soldes_vault(&b);
    assert_eq!(
        rebalancer_signe(&b, &vente_xlm_ech(&b, 300 * U, ECH)),
        Err(Erreur::VolumeDepasse)
    );
    assert_eq!(soldes_vault(&b), avant);
    // 12 h later the bucket has drained 500 points: 300 + 300 = 600, allowed.
    let t = T0 + FENETRE_VOLUME_S / 2;
    b.env.ledger().set_timestamp(t);
    assert_eq!(b.garde.volume_disponible_bps(&b.vault.address), 700);
    rebalancer_signe(&b, &vente_xlm_ech(&b, 300 * U, t + 300)).unwrap();
    // One full window later: everything is released.
    let t = t + FENETRE_VOLUME_S;
    b.env.ledger().set_timestamp(t);
    assert_eq!(b.garde.volume_disponible_bps(&b.vault.address), 1_000);
    // A rebalance that exceeds the cap on its own is rejected.
    assert_eq!(
        rebalancer_signe(&b, &vente_xlm_ech(&b, 1_100 * U, t + 300)),
        Err(Erreur::VolumeDepasse)
    );
}

#[test]
fn reglages_de_limites_hors_bornes_ou_sans_signature_refuses() {
    let b = banc();
    assert!(
        b.garde.try_set_limites(&1_000, &0).is_err(),
        "sans signature"
    );
    b.env.mock_all_auths();
    assert_eq!(
        err(b.garde.try_set_limites(&0, &0)),
        Erreur::ParametresInvalides
    );
    assert_eq!(
        err(b.garde.try_set_limites(&(VOLUME_PLAFOND_BPS + 1), &0)),
        Erreur::ParametresInvalides
    );
    assert_eq!(
        err(b.garde.try_set_limites(&1_000, &(DELAI_PLAFOND_S + 1))),
        Erreur::ParametresInvalides
    );
    b.garde.set_limites(&VOLUME_PLAFOND_BPS, &DELAI_PLAFOND_S);
    assert_eq!(b.garde.volume_max_bps(), VOLUME_PLAFOND_BPS);
    assert_eq!(b.garde.delai_min_s(), DELAI_PLAFOND_S);
}

#[test]
fn unwind_et_invest_ne_consomment_ni_volume_ni_delai() {
    let b = banc();
    let s = Address::generate(&b.env);
    let ins = vec![
        &b.env,
        Instruction::Unwind(s.clone(), 5),
        Instruction::Invest(s, 5),
    ];
    // Direct call to the volume accounting, in the guard's context (the mock vault would reject
    // these instructions for lack of a strategy, and revert everything).
    b.env.as_contract(&b.garde.address, || {
        let mut prix = Prix::new(&b.env, &b.oracle.address);
        noter_volume(&b.env, &mut prix, &b.vault.address, &ins).unwrap();
    });
    assert_eq!(b.garde.suivi(&b.vault.address), None);
}

// ----- Storage rent (review of 21 November 2026) -----

#[test]
fn le_rebalance_ne_prolonge_rien_et_prolonger_porte_a_la_cible() {
    use soroban_sdk::testutils::storage::Instance as _;
    let b = banc();
    let ttl = || {
        b.env
            .as_contract(&b.garde.address, || b.env.storage().instance().get_ttl())
    };
    let avant = ttl();
    assert!(
        avant < TTL_SEUIL,
        "instance neuve sous le seuil : l'ancien code l'aurait prolongée"
    );
    rebalancer_signe(&b, &vente_xlm_ech(&b, 500 * U, ECH)).unwrap();
    assert_eq!(
        ttl(),
        avant,
        "un rebalance de l'opérateur ne touche pas à la durée de vie"
    );
    b.garde.prolonger(); // no signature: anyone can pay
    assert_eq!(ttl(), TTL_CIBLE);
}

// ----- Admin event (review of 21 November 2026) -----

#[test]
fn accepter_admin_publie_un_evenement() {
    use soroban_sdk::testutils::Events as _;
    let b = banc();
    let nouvel = Address::generate(&b.env);
    b.env.mock_all_auths();
    b.garde.proposer_admin(&nouvel);
    b.garde.accepter_admin();
    let evts = b.env.events().all();
    assert!(!evts.events().is_empty(), "AdminChange publié");
}
