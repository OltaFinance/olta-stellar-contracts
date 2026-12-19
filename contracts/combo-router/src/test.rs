//! Tests of the combo-router. Tokens: real SAC contracts from the test environment.
//! Router, pair and vaults: mocks faithful to the Soroswap and DeFindex code (crate `mocks`).
//! Contract authorizations (`authorize_as_current_contract`) are never mocked:
//! only the user's signature is, through `mock_auths` with the exact expected tree.
extern crate std;

use super::*;
use mocks::paire::MaquettePaire;
use mocks::routeur::{MaquetteRouteur, MaquetteRouteurClient};
use mocks::vault::{MaquetteVault, MaquetteVaultClient};
use soroban_sdk::{
    testutils::{Address as _, AuthorizedFunction, Ledger, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    vec, Address, Env, IntoVal, Vec,
};

const T0: u64 = 1_800_000_000;
/// One unit of a 7-decimal token.
const U: i128 = 10_000_000;

struct Banc<'a> {
    env: Env,
    admin: Address,
    user: Address,
    usdc: Address,
    xlm: Address,
    eurc: Address,
    routeur: MaquetteRouteurClient<'a>,
    vault_a: MaquetteVaultClient<'a>,
    vault_b: MaquetteVaultClient<'a>,
    combo: ComboRouteurClient<'a>,
}

fn jeton(env: &Env) -> Address {
    env.register_stellar_asset_contract_v2(Address::generate(env))
        .address()
}

fn frapper(env: &Env, j: &Address, a: &Address, m: i128) {
    StellarAssetClient::new(env, j).mint(a, &m);
}

fn solde(env: &Env, j: &Address, a: &Address) -> i128 {
    TokenClient::new(env, j).balance(a)
}

/// Rates: 1 USDC = 5 XLM, 1 USDC = 0.9 EURC, 1 XLM = 0.18 EURC.
/// Vault A = [XLM, USDC], reserves 5,000 / 1,000. Vault B = [XLM, EURC], reserves 5,000 / 900.
fn banc<'a>() -> Banc<'a> {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let user = Address::generate(&env);
    let fondateur = Address::generate(&env);
    let (usdc, xlm, eurc) = (jeton(&env), jeton(&env), jeton(&env));

    let paire = env.register(MaquettePaire, ());
    let routeur =
        MaquetteRouteurClient::new(&env, &env.register(MaquetteRouteur, (paire.clone(),)));
    routeur.regler_taux(&usdc, &xlm, &5, &1);
    routeur.regler_taux(&usdc, &eurc, &9, &10);
    routeur.regler_taux(&xlm, &eurc, &18, &100);
    for j in [&usdc, &xlm, &eurc] {
        frapper(&env, j, &paire, 1_000_000 * U);
    }

    let manager = Address::generate(&env);
    let vault_a = MaquetteVaultClient::new(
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
    let vault_b = MaquetteVaultClient::new(
        &env,
        &env.register(
            MaquetteVault,
            (
                vec![&env, xlm.clone(), eurc.clone()],
                routeur.address.clone(),
                manager.clone(),
                manager.clone(),
            ),
        ),
    );
    frapper(&env, &xlm, &fondateur, 10_000 * U);
    frapper(&env, &usdc, &fondateur, 1_000 * U);
    frapper(&env, &eurc, &fondateur, 900 * U);
    vault_a.deposit(
        &vec![&env, 5_000 * U, 1_000 * U],
        &vec![&env, 0, 0],
        &fondateur,
        &false,
    );
    vault_b.deposit(
        &vec![&env, 5_000 * U, 900 * U],
        &vec![&env, 0, 0],
        &fondateur,
        &false,
    );

    let combo = ComboRouteurClient::new(
        &env,
        &env.register(ComboRouteur, (admin.clone(), routeur.address.clone())),
    );
    combo.autoriser_vault(&vault_a.address, &true);
    combo.autoriser_vault(&vault_b.address, &true);
    frapper(&env, &usdc, &user, 1_000 * U);
    frapper(&env, &xlm, &user, 1_000 * U);
    env.set_auths(&[]);
    // Test bench budget lifted: after a two-vault combo, the authorization recording done by the
    // test bench (testutils, after the call) exceeds the default limit, while the combo alone
    // stays at 4.8 M instructions. The real cost of a combo is measured and bounded in `mesure_budget_nominal`.
    env.cost_estimate().budget().reset_unlimited();
    Banc {
        env,
        admin,
        user,
        usdc,
        xlm,
        eurc,
        routeur,
        vault_a,
        vault_b,
        combo,
    }
}

fn swap(env: &Env, chemin: &[&Address], entree: i128, min: i128) -> SwapActif {
    let mut c = Vec::new(env);
    for a in chemin {
        c.push_back((*a).clone());
    }
    SwapActif {
        chemin: c,
        montant_entree: entree,
        sortie_min: min,
        reliquat_max_au_vault: 0,
    }
}

/// 600 USDC: 400 to A (200 into XLM, 200 stay USDC), 200 to B (100 into XLM, 100 into EURC).
fn ordres_nominaux(b: &Banc) -> Vec<OrdreVault> {
    let e = &b.env;
    vec![
        e,
        OrdreVault {
            vault: b.vault_a.address.clone(),
            montant_entree: 400 * U,
            swaps: vec![
                e,
                swap(e, &[&b.usdc, &b.xlm], 200 * U, 990 * U),
                swap(e, &[&b.usdc], 200 * U, 0),
            ],
            parts_min: 1,
        },
        OrdreVault {
            vault: b.vault_b.address.clone(),
            montant_entree: 200 * U,
            swaps: vec![
                e,
                swap(e, &[&b.usdc, &b.xlm], 100 * U, 495 * U),
                swap(e, &[&b.usdc, &b.eurc], 100 * U, 89 * U),
            ],
            parts_min: 1,
        },
    ]
}

fn signer_combo(
    b: &Banc,
    total: i128,
    ordres: &Vec<OrdreVault>,
    echeance: u64,
    montant_signe: i128,
) {
    let e = &b.env;
    let transfert = MockAuthInvoke {
        contract: &b.usdc,
        fn_name: "transfer",
        args: (b.user.clone(), b.combo.address.clone(), montant_signe).into_val(e),
        sub_invokes: &[],
    };
    let racine = MockAuthInvoke {
        contract: &b.combo.address,
        fn_name: "combo",
        args: (
            b.user.clone(),
            b.usdc.clone(),
            total,
            ordres.clone(),
            echeance,
        )
            .into_val(e),
        sub_invokes: core::slice::from_ref(&transfert),
    };
    e.mock_auths(&[MockAuth {
        address: &b.user,
        invoke: &racine,
    }]);
}

/// Snapshot of the balances that matter, to check "all or nothing".
fn photo(b: &Banc) -> std::vec::Vec<i128> {
    let e = &b.env;
    let mut v = std::vec::Vec::new();
    for qui in [
        &b.user,
        &b.combo.address,
        &b.vault_a.address,
        &b.vault_b.address,
    ] {
        for j in [&b.usdc, &b.xlm, &b.eurc] {
            v.push(solde(e, j, qui));
        }
    }
    v.push(b.vault_a.balance(&b.user));
    v.push(b.vault_b.balance(&b.user));
    v.push(b.vault_a.total_supply());
    v.push(b.vault_b.total_supply());
    v
}

fn err<T, C>(r: Result<T, Result<Erreur, C>>) -> Erreur {
    match r {
        Err(Ok(e)) => e,
        Ok(_) => panic!("erreur de contrat attendue, l'appel a réussi"),
        Err(Err(_)) => panic!("erreur de contrat attendue, erreur d'hôte reçue"),
    }
}

// ----- Nominal path, exact signature -----

#[test]
fn combo_nominal_deux_vaults_une_signature() {
    let b = banc();
    let e = &b.env;
    let ordres = ordres_nominaux(&b);
    let echeance = T0 + 300;
    let parts_a_avant = b.vault_a.total_supply();
    let parts_b_avant = b.vault_b.total_supply();
    signer_combo(&b, 600 * U, &ordres, echeance, 600 * U);
    let r = b
        .combo
        .combo(&b.user, &b.usdc, &(600 * U), &ordres, &echeance);

    // A: 1,000 XLM + 200 USDC, exactly at the 5:1 ratio. Shares = total × 1000/5000.
    let ra = r.get(0).unwrap();
    assert_eq!(ra.deposes, vec![e, 1_000 * U, 200 * U]);
    assert_eq!(ra.reliquats, vec![e, 0, 0]);
    assert_eq!(ra.parts, parts_a_avant * 1_000 / 5_000);
    // B: 500 XLM + 90 EURC, at the 5000:900 ratio.
    let rb = r.get(1).unwrap();
    assert_eq!(rb.deposes, vec![e, 500 * U, 90 * U]);
    assert_eq!(rb.parts, parts_b_avant * 500 / 5_000);

    assert_eq!(solde(e, &b.usdc, &b.user), 400 * U);
    assert_eq!(b.vault_a.balance(&b.user), ra.parts);
    assert_eq!(b.vault_b.balance(&b.user), rb.parts);
    // The combo keeps nothing.
    for j in [&b.usdc, &b.xlm, &b.eurc] {
        assert_eq!(solde(e, j, &b.combo.address), 0);
    }
    assert_eq!(b.vault_a.balance(&b.combo.address), 0);
    assert_eq!(b.vault_b.balance(&b.combo.address), 0);
}

#[test]
fn l_utilisateur_ne_signe_que_le_combo_et_son_transfert() {
    let b = banc();
    let e = &b.env;
    let ordres = ordres_nominaux(&b);
    e.mock_all_auths();
    b.combo
        .combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300));
    let auths = e.auths();
    let de_l_user: std::vec::Vec<_> = auths.iter().filter(|(a, _)| *a == b.user).collect();
    assert_eq!(
        de_l_user.len(),
        1,
        "une seule racine signée par l'utilisateur"
    );
    let (_, inv) = de_l_user[0];
    match &inv.function {
        AuthorizedFunction::Contract((c, f, _)) => {
            assert_eq!(c, &b.combo.address);
            assert_eq!(f, &soroban_sdk::Symbol::new(e, "combo"));
        }
        _ => panic!("racine inattendue"),
    }
    assert_eq!(
        inv.sub_invocations.len(),
        1,
        "un seul sous-appel : le transfert USDC"
    );
    match &inv.sub_invocations[0].function {
        AuthorizedFunction::Contract((c, f, args)) => {
            assert_eq!(c, &b.usdc);
            assert_eq!(f, &soroban_sdk::Symbol::new(e, "transfer"));
            let attendu: Vec<soroban_sdk::Val> =
                (b.user.clone(), b.combo.address.clone(), 600 * U).into_val(e);
            assert_eq!(args, &attendu);
        }
        _ => panic!("sous-appel inattendu"),
    }
    assert!(inv.sub_invocations[0].sub_invocations.is_empty());
}

// ----- Rejected authorizations -----

#[test]
fn sans_signature_refuse_et_rien_ne_bouge() {
    let b = banc();
    let avant = photo(&b);
    assert!(b
        .combo
        .try_combo(
            &b.user,
            &b.usdc,
            &(600 * U),
            &ordres_nominaux(&b),
            &(T0 + 300)
        )
        .is_err());
    assert_eq!(photo(&b), avant);
}

#[test]
fn signature_sur_un_autre_montant_refusee() {
    let b = banc();
    let ordres = ordres_nominaux(&b);
    let avant = photo(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 599 * U);
    assert!(b
        .combo
        .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))
        .is_err());
    assert_eq!(photo(&b), avant);
}

#[test]
fn signature_d_un_tiers_ne_debite_pas_l_utilisateur() {
    let b = banc();
    let e = &b.env;
    let tiers = Address::generate(e);
    let ordres = ordres_nominaux(&b);
    let avant = photo(&b);
    let racine = MockAuthInvoke {
        contract: &b.combo.address,
        fn_name: "combo",
        args: (
            b.user.clone(),
            b.usdc.clone(),
            600 * U,
            ordres.clone(),
            T0 + 300,
        )
            .into_val(e),
        sub_invokes: &[],
    };
    e.mock_auths(&[MockAuth {
        address: &tiers,
        invoke: &racine,
    }]);
    assert!(b
        .combo
        .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))
        .is_err());
    assert_eq!(photo(&b), avant);
}

#[test]
fn administration_sans_signature_refusee() {
    let b = banc();
    let v = Address::generate(&b.env);
    assert!(b.combo.try_autoriser_vault(&v, &true).is_err());
    assert!(b.combo.try_set_pause(&true).is_err());
    assert!(b.combo.try_proposer_admin(&v).is_err());
    assert!(!b.combo.vault_autorise(&v));
    assert!(!b.combo.en_pause());
    assert_eq!(b.combo.admin(), b.admin);
}

// ----- All or nothing -----

#[test]
fn sortie_minimale_non_atteinte_tout_est_annule() {
    let b = banc();
    let e = &b.env;
    let mut ordres = ordres_nominaux(&b);
    let mut o = ordres.get(1).unwrap();
    o.swaps
        .set(1, swap(e, &[&b.usdc, &b.eurc], 100 * U, 91 * U)); // the router only gives 90
    ordres.set(1, o);
    let avant = photo(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 600 * U);
    assert!(b
        .combo
        .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))
        .is_err());
    assert_eq!(
        photo(&b),
        avant,
        "le dépôt dans A, déjà fait, est annulé aussi"
    );
}

#[test]
fn routeur_qui_verse_moins_qu_annonce_detecte_par_le_solde() {
    let b = banc();
    b.routeur.regler_triche(&true);
    let ordres = ordres_nominaux(&b);
    let avant = photo(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 600 * U);
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))),
        Erreur::SortieInsuffisante
    );
    assert_eq!(photo(&b), avant);
}

#[test]
fn parts_minimales_non_atteintes_tout_est_annule() {
    let b = banc();
    let mut ordres = ordres_nominaux(&b);
    let mut o = ordres.get(1).unwrap();
    o.parts_min = i128::MAX;
    ordres.set(1, o);
    let avant = photo(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 600 * U);
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))),
        Erreur::PartsInsuffisantes
    );
    assert_eq!(photo(&b), avant);
}

#[test]
fn vault_qui_tire_plus_que_calcule_echoue_sur_l_autorisation() {
    // The combo authorizes only the exact amount: a vault pulling 1 more unit is rejected by the token.
    let b = banc();
    b.vault_b.regler_deviation(&true);
    let ordres = ordres_nominaux(&b);
    let avant = photo(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 600 * U);
    assert!(b
        .combo
        .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))
        .is_err());
    assert_eq!(photo(&b), avant);
}

#[test]
fn reentree_pendant_le_depot_refusee_par_l_hote() {
    let b = banc();
    b.vault_a.regler_reentree(&Some(b.combo.address.clone()));
    let ordres = ordres_nominaux(&b);
    let avant = photo(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 600 * U);
    assert!(b
        .combo
        .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300))
        .is_err());
    assert_eq!(photo(&b), avant);
}

// ----- Deadline -----

#[test]
fn echeance_depassee_ou_trop_lointaine() {
    let b = banc();
    let ordres = ordres_nominaux(&b);
    b.env.mock_all_auths();
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &T0)),
        Erreur::EcheanceDepassee
    );
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 - 1))),
        Erreur::EcheanceDepassee
    );
    assert_eq!(
        err(b.combo.try_combo(
            &b.user,
            &b.usdc,
            &(600 * U),
            &ordres,
            &(T0 + HORIZON_ECHEANCE_S + 1)
        )),
        Erreur::EcheanceTropLointaine
    );
    assert!(b
        .combo
        .try_combo(
            &b.user,
            &b.usdc,
            &(600 * U),
            &ordres,
            &(T0 + HORIZON_ECHEANCE_S)
        )
        .is_ok());
}

// ----- Zero, negative and inconsistent amounts -----

#[test]
fn montants_nuls_negatifs_et_sommes_incoherentes() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let ech = T0 + 300;
    let base = ordres_nominaux(&b);

    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(0), &base, &ech)),
        Erreur::MontantInvalide
    );
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(-600 * U), &base, &ech)),
        Erreur::MontantInvalide
    );
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(601 * U), &base, &ech)),
        Erreur::SommeIncoherente
    );

    let mut o = base.clone();
    let mut a = o.get(0).unwrap();
    a.montant_entree = 0;
    o.set(0, a);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::MontantInvalide
    );

    let mut o = base.clone();
    let mut a = o.get(0).unwrap();
    a.montant_entree = 401 * U;
    o.set(0, a);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(601 * U), &o, &ech)),
        Erreur::SommeIncoherente
    );

    let mut o = base.clone();
    let mut a = o.get(0).unwrap();
    a.swaps = vec![
        e,
        swap(e, &[&b.usdc, &b.xlm], 500 * U, 1),
        swap(e, &[&b.usdc], -100 * U, 0),
    ];
    o.set(0, a);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::MontantInvalide
    );

    let mut o = base.clone();
    let mut a = o.get(0).unwrap();
    a.swaps.set(0, swap(e, &[&b.usdc, &b.xlm], 200 * U, 0));
    o.set(0, a);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::SortieMinNulle
    );

    let mut o = base.clone();
    let mut a = o.get(0).unwrap();
    a.parts_min = 0;
    o.set(0, a);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::PartsMinNulles
    );
}

// ----- Vaults and paths -----

#[test]
fn liste_blanche_doublons_et_nombre_de_vaults() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let ech = T0 + 300;
    let base = ordres_nominaux(&b);

    b.combo.autoriser_vault(&b.vault_b.address, &false);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &base, &ech)),
        Erreur::VaultNonAutorise
    );
    b.combo.autoriser_vault(&b.vault_b.address, &true);

    let mut double = base.clone();
    let mut o = double.get(1).unwrap();
    o.vault = b.vault_a.address.clone();
    double.set(1, o);
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(600 * U), &double, &ech)),
        Erreur::VaultEnDouble
    );

    let vide: Vec<OrdreVault> = Vec::new(e);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &vide, &ech)),
        Erreur::OrdresVides
    );

    let mut trop = Vec::new(e);
    for _ in 0..(MAX_VAULTS + 1) {
        trop.push_back(base.get(0).unwrap());
    }
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(400 * U * 6), &trop, &ech)),
        Erreur::TropDeVaults
    );
}

#[test]
fn chemins_invalides_refuses() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let ech = T0 + 300;
    let remplacer = |i: u32, s: SwapActif| {
        let mut o = ordres_nominaux(&b);
        let mut a = o.get(0).unwrap();
        a.swaps.set(i, s);
        o.set(0, a);
        o
    };
    // Last element differs from the vault asset (A = [XLM, USDC]).
    let o = remplacer(0, swap(e, &[&b.usdc, &b.eurc], 200 * U, 1));
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::CheminInvalide
    );
    // Path that does not start from the payment token.
    let o = remplacer(0, swap(e, &[&b.eurc, &b.xlm], 200 * U, 1));
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::CheminInvalide
    );
    // Loop back to the payment token.
    let o = remplacer(1, swap(e, &[&b.usdc, &b.xlm, &b.usdc], 200 * U, 1));
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::CheminInvalide
    );
    // Path too long.
    let o = remplacer(
        0,
        swap(e, &[&b.usdc, &b.eurc, &b.usdc, &b.eurc, &b.xlm], 200 * U, 1),
    );
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::CheminInvalide
    );
    // Wrong number of swaps for the vault.
    let mut o = ordres_nominaux(&b);
    let mut a = o.get(0).unwrap();
    a.swaps = vec![e, swap(e, &[&b.usdc, &b.xlm], 400 * U, 1)];
    o.set(0, a);
    assert_eq!(
        err(b.combo.try_combo(&b.user, &b.usdc, &(600 * U), &o, &ech)),
        Erreur::NombreActifsIncoherent
    );
}

// ----- Leftovers and rounding -----

#[test]
fn reliquat_rendu_quand_la_repartition_n_est_pas_celle_du_vault() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    // 300 USDC to A: 200 into XLM (1,000 XLM) and 100 in USDC. The vault ratio is 5:1,
    // so the limiting asset here is USDC: 100 USDC require 500 XLM, and 500 XLM are returned.
    let ordres = vec![
        e,
        OrdreVault {
            vault: b.vault_a.address.clone(),
            montant_entree: 300 * U,
            swaps: vec![
                e,
                swap(e, &[&b.usdc, &b.xlm], 200 * U, 1),
                swap(e, &[&b.usdc], 100 * U, 0),
            ],
            parts_min: 1,
        },
    ];
    let xlm_avant = solde(e, &b.xlm, &b.user);
    let r = b
        .combo
        .combo(&b.user, &b.usdc, &(300 * U), &ordres, &(T0 + 300))
        .get(0)
        .unwrap();
    assert_eq!(r.deposes, vec![e, 500 * U, 100 * U]);
    assert_eq!(r.reliquats, vec![e, 500 * U, 0]);
    assert_eq!(solde(e, &b.xlm, &b.user), xlm_avant + 500 * U);
    assert_eq!(solde(e, &b.xlm, &b.combo.address), 0);
}

#[test]
fn arrondi_au_dessus_comme_defindex_et_autorisation_exacte() {
    // Reserves 3 / 7 raw units: amounts that are not the binding one round up.
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let fondateur = Address::generate(e);
    let v = MaquetteVaultClient::new(
        e,
        &e.register(
            MaquetteVault,
            (
                vec![e, b.xlm.clone(), b.usdc.clone()],
                b.routeur.address.clone(),
                b.admin.clone(),
                b.admin.clone(),
            ),
        ),
    );
    frapper(e, &b.xlm, &fondateur, 3_000_001);
    frapper(e, &b.usdc, &fondateur, 7_000_003);
    v.deposit(
        &vec![e, 3_000_001, 7_000_003],
        &vec![e, 0, 0],
        &fondateur,
        &false,
    );
    b.combo.autoriser_vault(&v.address, &true);
    // 1 USDC -> 5 XLM, 12 USDC stay USDC. XLM is binding: USDC = ceil(7_000_003 × 50_000_000 / 3_000_001).
    let ordres = vec![
        e,
        OrdreVault {
            vault: v.address.clone(),
            montant_entree: 13 * U,
            swaps: vec![
                e,
                swap(e, &[&b.usdc, &b.xlm], U, 1),
                swap(e, &[&b.usdc], 12 * U, 0),
            ],
            parts_min: 1,
        },
    ];
    let r = b
        .combo
        .combo(&b.user, &b.usdc, &(13 * U), &ordres, &(T0 + 300))
        .get(0)
        .unwrap();
    let p = 7_000_003i128 * 50_000_000;
    let attendu = p / 3_000_001 + if p % 3_000_001 != 0 { 1 } else { 0 };
    assert_eq!(r.deposes, vec![e, 50_000_000, attendu]);
    assert_eq!(r.reliquats, vec![e, 0, 12 * U - attendu]);
}

#[test]
fn premier_depot_dans_un_vault_vide() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let v = MaquetteVaultClient::new(
        e,
        &e.register(
            MaquetteVault,
            (
                vec![e, b.xlm.clone(), b.eurc.clone()],
                b.routeur.address.clone(),
                b.admin.clone(),
                b.admin.clone(),
            ),
        ),
    );
    b.combo.autoriser_vault(&v.address, &true);
    let ordres = vec![
        e,
        OrdreVault {
            vault: v.address.clone(),
            montant_entree: 20 * U,
            swaps: vec![
                e,
                swap(e, &[&b.usdc, &b.xlm], 10 * U, 1),
                swap(e, &[&b.usdc, &b.eurc], 10 * U, 1),
            ],
            parts_min: 1,
        },
    ];
    let r = b
        .combo
        .combo(&b.user, &b.usdc, &(20 * U), &ordres, &(T0 + 300))
        .get(0)
        .unwrap();
    // DeFindex: shares = raw sum, with 1,000 units locked in the vault.
    assert_eq!(r.deposes, vec![e, 50 * U, 9 * U]);
    assert_eq!(r.parts, 59 * U - 1_000);
    assert_eq!(v.balance(&b.user), 59 * U - 1_000);
}

// ----- Pause -----

#[test]
fn pause_bloque_le_combo() {
    let b = banc();
    b.env.mock_all_auths();
    b.combo.set_pause(&true);
    assert_eq!(
        err(b.combo.try_combo(
            &b.user,
            &b.usdc,
            &(600 * U),
            &ordres_nominaux(&b),
            &(T0 + 300)
        )),
        Erreur::EnPause
    );
    b.combo.set_pause(&false);
    assert!(b
        .combo
        .try_combo(
            &b.user,
            &b.usdc,
            &(600 * U),
            &ordres_nominaux(&b),
            &(T0 + 300)
        )
        .is_ok());
}

// ----- Multi-token variant -----

#[test]
fn combo_multi_usdc_et_xlm() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    // A: 500 XLM from the wallet + 100 USDC direct. B: 250 XLM from the wallet + 50 USDC -> 45 EURC.
    let paiements = vec![
        e,
        Paiement {
            jeton: b.usdc.clone(),
            montant: 150 * U,
        },
        Paiement {
            jeton: b.xlm.clone(),
            montant: 750 * U,
        },
    ];
    let ordres = vec![
        e,
        OrdreVaultMulti {
            vault: b.vault_a.address.clone(),
            swaps: vec![
                e,
                swap(e, &[&b.xlm], 500 * U, 0),
                swap(e, &[&b.usdc], 100 * U, 0),
            ],
            parts_min: 1,
        },
        OrdreVaultMulti {
            vault: b.vault_b.address.clone(),
            swaps: vec![
                e,
                swap(e, &[&b.xlm], 250 * U, 0),
                swap(e, &[&b.usdc, &b.eurc], 50 * U, 44 * U),
            ],
            parts_min: 1,
        },
    ];
    let r = b
        .combo
        .combo_multi(&b.user, &paiements, &ordres, &(T0 + 300));
    assert_eq!(r.get(0).unwrap().deposes, vec![e, 500 * U, 100 * U]);
    assert_eq!(r.get(1).unwrap().deposes, vec![e, 250 * U, 45 * U]);
    assert_eq!(solde(e, &b.usdc, &b.user), 850 * U);
    assert_eq!(solde(e, &b.xlm, &b.user), 250 * U);

    // Inconsistent sum per token, duplicate token, empty list.
    let mut faux = paiements.clone();
    faux.set(
        1,
        Paiement {
            jeton: b.xlm.clone(),
            montant: 751 * U,
        },
    );
    assert_eq!(
        err(b
            .combo
            .try_combo_multi(&b.user, &faux, &ordres, &(T0 + 300))),
        Erreur::SommeIncoherente
    );
    let double = vec![
        e,
        Paiement {
            jeton: b.usdc.clone(),
            montant: 150 * U,
        },
        Paiement {
            jeton: b.usdc.clone(),
            montant: 1,
        },
    ];
    assert_eq!(
        err(b
            .combo
            .try_combo_multi(&b.user, &double, &ordres, &(T0 + 300))),
        Erreur::PaiementsInvalides
    );
    let vide: Vec<Paiement> = Vec::new(e);
    assert_eq!(
        err(b
            .combo
            .try_combo_multi(&b.user, &vide, &ordres, &(T0 + 300))),
        Erreur::PaiementsInvalides
    );
}

// ----- Pure computation of deposit amounts -----

#[test]
fn montants_depot_cas_limites() {
    let e = Env::default();
    // A single asset.
    assert_eq!(
        montants_depot(&e, &vec![&e, 100], &vec![&e, 10], 50),
        Ok((vec![&e, 10], 5))
    );
    assert_eq!(
        montants_depot(&e, &vec![&e, 0], &vec![&e, 10], 50),
        Err(Erreur::DepotImpossible)
    );
    // Empty vault: everything is taken, shares = sum.
    assert_eq!(
        montants_depot(&e, &vec![&e, 0, 0], &vec![&e, 3, 4], 0),
        Ok((vec![&e, 3, 4], 7))
    );
    // First asset as the binding one fits.
    assert_eq!(
        montants_depot(&e, &vec![&e, 100, 50], &vec![&e, 10, 6], 150),
        Ok((vec![&e, 10, 5], 15))
    );
    // First asset does not fit, the second one is binding.
    assert_eq!(
        montants_depot(&e, &vec![&e, 100, 50], &vec![&e, 10, 4], 150),
        Ok((vec![&e, 8, 4], 12))
    );
    // Desired amount of zero for an asset with a non-zero reserve: DeFindex fails.
    assert_eq!(
        montants_depot(&e, &vec![&e, 100, 50], &vec![&e, 0, 4], 150),
        Err(Erreur::DepotImpossible)
    );
    // Zero reserve on one asset: skipped, amount 0.
    assert_eq!(
        montants_depot(&e, &vec![&e, 100, 0], &vec![&e, 10, 4], 150),
        Ok((vec![&e, 10, 0], 15))
    );
    // Different lengths.
    assert_eq!(
        montants_depot(&e, &vec![&e, 100, 0], &vec![&e, 10], 150),
        Err(Erreur::DepotIncoherent)
    );
    // Overflow.
    assert_eq!(
        montants_depot(&e, &vec![&e, 1, i128::MAX], &vec![&e, 2, 2], 1),
        Err(Erreur::Debordement)
    );
}

#[test]
fn changement_d_admin_en_deux_temps() {
    let b = banc();
    let e = &b.env;
    let nouvel = Address::generate(e);
    e.mock_all_auths();
    b.combo.proposer_admin(&nouvel);
    assert_eq!(b.combo.admin(), b.admin);
    b.combo.accepter_admin();
    assert_eq!(b.combo.admin(), nouvel);
    assert_eq!(err(b.combo.try_accepter_admin()), Erreur::AucunAdminPropose);
}

#[test]
fn mesure_budget_nominal() {
    let b = banc();
    let ordres = ordres_nominaux(&b);
    b.env.mock_all_auths();
    b.env
        .cost_estimate()
        .budget()
        .reset_limits(10_000_000_000, 10_000_000_000);
    b.combo
        .combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300));
    let (cpu, mem) = (
        b.env.cost_estimate().budget().cpu_instruction_cost(),
        b.env.cost_estimate().budget().memory_bytes_cost(),
    );
    std::println!("BUDGET combo nominal (contrats natifs, pas wasm) : cpu={cpu} mem={mem}");
    // Order of magnitude only: the real wasm cost is read from simulation on testnet.
    assert!(cpu < 100_000_000 && mem < 41_943_040);
}

// ----- Leg cap (review of 21 November 2026) -----

fn ordres_directs(b: &Banc, vaults: &[Address], par_vault: &[u32]) -> (Vec<OrdreVaultMulti>, i128) {
    let e = &b.env;
    let mut ordres = Vec::new(e);
    let mut total = 0;
    for (v, n) in vaults.iter().zip(par_vault) {
        let mut swaps = Vec::new(e);
        for _ in 0..*n {
            swaps.push_back(swap(e, &[&b.usdc], 1, 0));
            total += 1;
        }
        ordres.push_back(OrdreVaultMulti {
            vault: v.clone(),
            swaps,
            parts_min: 1,
        });
    }
    (ordres, total)
}

#[test]
fn plafond_de_jambes_15_passent_16_refusees() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let vaults: std::vec::Vec<Address> = (0..4).map(|_| Address::generate(e)).collect();
    for v in &vaults {
        b.combo.autoriser_vault(v, &true);
    }
    let verifier = |ordres: &Vec<OrdreVaultMulti>, total: i128| {
        let attendus = soroban_sdk::map![e, (b.usdc.clone(), total)];
        e.as_contract(&b.combo.address, || verifier_ordres(e, ordres, &attendus))
    };
    // 8 + 7 = 15 legs (MAX_JAMBES): the check passes.
    assert_eq!(MAX_JAMBES, 15);
    let (o, t) = ordres_directs(&b, &vaults[..2], &[8, 7]);
    assert_eq!(verifier(&o, t), Ok(()));
    // 8 + 7 + 1 = 16: rejected.
    let (o, t) = ordres_directs(&b, &vaults[..3], &[8, 7, 1]);
    assert_eq!(verifier(&o, t), Err(Erreur::TropDeJambes));
    // 15 assets including one two-hop swap (2 legs): 16, rejected.
    let (mut o, t) = ordres_directs(&b, &vaults[..2], &[8, 7]);
    let mut v = o.get(1).unwrap();
    v.swaps.set(6, swap(e, &[&b.usdc, &b.xlm, &b.eurc], 1, 1));
    o.set(1, v);
    assert_eq!(verifier(&o, t), Err(Erreur::TropDeJambes));
    // Through the combo itself: named error.
    let ordres: Vec<OrdreVault> = {
        let mut r = Vec::new(e);
        for (v, n) in vaults.iter().zip([8u32, 7, 1]) {
            let mut swaps = Vec::new(e);
            for _ in 0..n {
                swaps.push_back(swap(e, &[&b.usdc], U, 0));
            }
            r.push_back(OrdreVault {
                vault: v.clone(),
                montant_entree: n as i128 * U,
                swaps,
                parts_min: 1,
            });
        }
        r
    };
    assert_eq!(
        err(b
            .combo
            .try_combo(&b.user, &b.usdc, &(16 * U), &ordres, &(T0 + 300))),
        Erreur::TropDeJambes
    );
}

// ----- Leftovers left to the vault under a signed threshold (review of 21 November 2026) -----

fn ordre_reliquat_500(b: &Banc, vault: &Address, actif: &Address, seuil: i128) -> Vec<OrdreVault> {
    let e = &b.env;
    // 200 USDC give 1,000 of the asset, plus 100 USDC direct. The vault's 5:1 ratio takes only 500: leftover 500.
    let mut s = swap(e, &[&b.usdc, actif], 200 * U, 1);
    s.reliquat_max_au_vault = seuil;
    vec![
        e,
        OrdreVault {
            vault: vault.clone(),
            montant_entree: 300 * U,
            swaps: vec![e, s, swap(e, &[&b.usdc], 100 * U, 0)],
            parts_min: 1,
        },
    ]
}

#[test]
fn reliquat_sous_le_seuil_laisse_au_vault() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let xlm_user = solde(e, &b.xlm, &b.user);
    let xlm_vault = solde(e, &b.xlm, &b.vault_a.address);
    let parts_totales = b.vault_a.total_supply();
    let r = b
        .combo
        .combo(
            &b.user,
            &b.usdc,
            &(300 * U),
            &ordre_reliquat_500(&b, &b.vault_a.address, &b.xlm, 500 * U),
            &(T0 + 300),
        )
        .get(0)
        .unwrap();
    assert_eq!(r.reliquats, vec![e, 500 * U, 0]);
    assert_eq!(r.laisses_au_vault, vec![e, 500 * U, 0]);
    assert_eq!(solde(e, &b.xlm, &b.user), xlm_user, "rien rendu");
    assert_eq!(
        solde(e, &b.xlm, &b.vault_a.address),
        xlm_vault + 1_000 * U,
        "dépôt 500 plus reliquat 500 au vault"
    );
    assert_eq!(
        b.vault_a.total_supply(),
        parts_totales + r.parts,
        "le don n'émet aucune part"
    );
    for j in [&b.usdc, &b.xlm, &b.eurc] {
        assert_eq!(solde(e, j, &b.combo.address), 0);
    }
}

#[test]
fn reliquat_au_dessus_du_seuil_rendu() {
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let xlm_user = solde(e, &b.xlm, &b.user);
    let r = b
        .combo
        .combo(
            &b.user,
            &b.usdc,
            &(300 * U),
            &ordre_reliquat_500(&b, &b.vault_a.address, &b.xlm, 500 * U - 1),
            &(T0 + 300),
        )
        .get(0)
        .unwrap();
    assert_eq!(r.reliquats, vec![e, 500 * U, 0]);
    assert_eq!(r.laisses_au_vault, vec![e, 0, 0]);
    assert_eq!(solde(e, &b.xlm, &b.user), xlm_user + 500 * U);
    assert_eq!(solde(e, &b.xlm, &b.combo.address), 0);
}

#[test]
fn seuil_de_reliquat_negatif_refuse() {
    let b = banc();
    b.env.mock_all_auths();
    assert_eq!(
        err(b.combo.try_combo(
            &b.user,
            &b.usdc,
            &(300 * U),
            &ordre_reliquat_500(&b, &b.vault_a.address, &b.xlm, -1),
            &(T0 + 300)
        )),
        Erreur::MontantInvalide
    );
}

/// Classic token with no trustline on the user side: emulated by a revocable SAC where the
/// user's balance is deauthorized. A transfer to the user fails, as on mainnet.
#[test]
fn sans_trustline_le_chemin_rendu_echoue_le_chemin_vault_passe() {
    use soroban_sdk::testutils::IssuerFlags;
    let b = banc();
    let e = &b.env;
    e.mock_all_auths();
    let sac = e.register_stellar_asset_contract_v2(Address::generate(e));
    sac.issuer().set_flag(IssuerFlags::RevocableFlag);
    let classique = sac.address();
    StellarAssetClient::new(e, &classique).set_authorized(&b.user, &false);
    // USDC to classic pool at 5 for 1, vault [classic, USDC] with reserves 5,000 / 1,000.
    let paire = b.routeur.router_pair_for(&b.usdc, &classique);
    b.routeur.regler_taux(&b.usdc, &classique, &5, &1);
    frapper(e, &classique, &paire, 1_000_000 * U);
    let fondateur = Address::generate(e);
    let v = MaquetteVaultClient::new(
        e,
        &e.register(
            MaquetteVault,
            (
                vec![e, classique.clone(), b.usdc.clone()],
                b.routeur.address.clone(),
                b.admin.clone(),
                b.admin.clone(),
            ),
        ),
    );
    frapper(e, &classique, &fondateur, 5_000 * U);
    frapper(e, &b.usdc, &fondateur, 1_000 * U);
    v.deposit(
        &vec![e, 5_000 * U, 1_000 * U],
        &vec![e, 0, 0],
        &fondateur,
        &false,
    );
    b.combo.autoriser_vault(&v.address, &true);

    // "Returned" path (threshold 0): the leftover of 500 cannot go to the user, so everything reverts.
    let usdc_avant = solde(e, &b.usdc, &b.user);
    let parts_avant = v.total_supply();
    assert!(b
        .combo
        .try_combo(
            &b.user,
            &b.usdc,
            &(300 * U),
            &ordre_reliquat_500(&b, &v.address, &classique, 0),
            &(T0 + 300)
        )
        .is_err());
    assert_eq!(solde(e, &b.usdc, &b.user), usdc_avant);
    assert_eq!(v.total_supply(), parts_avant);
    // "Vault" path (threshold covering the leftover): the combo succeeds and the shares arrive.
    let r = b
        .combo
        .combo(
            &b.user,
            &b.usdc,
            &(300 * U),
            &ordre_reliquat_500(&b, &v.address, &classique, 500 * U),
            &(T0 + 300),
        )
        .get(0)
        .unwrap();
    assert_eq!(r.laisses_au_vault, vec![e, 500 * U, 0]);
    assert_eq!(v.balance(&b.user), r.parts);
    assert_eq!(solde(e, &classique, &b.combo.address), 0);
}

// ----- Rent (review of 21 November 2026) -----

#[test]
fn le_combo_ne_prolonge_rien_et_prolonger_porte_a_la_cible() {
    use soroban_sdk::testutils::storage::{Instance as _, Persistent as _};
    let b = banc();
    let e = &b.env;
    let ttl_instance = || e.as_contract(&b.combo.address, || e.storage().instance().get_ttl());
    let ttl_liste = |v: &Address| {
        e.as_contract(&b.combo.address, || {
            e.storage()
                .persistent()
                .get_ttl(&Cle::VaultAutorise(v.clone()))
        })
    };
    assert_eq!(ttl_instance(), TTL_CIBLE);
    assert_eq!(ttl_liste(&b.vault_a.address), TTL_CIBLE);
    // 24 days later: 6 days left, below the threshold (the old combo would have extended at the buyer's expense).
    e.ledger()
        .set_sequence_number(e.ledger().sequence() + 24 * JOUR_LEDGERS);
    let (i0, a0) = (ttl_instance(), ttl_liste(&b.vault_a.address));
    assert!(i0 < TTL_SEUIL);
    let ordres = ordres_nominaux(&b);
    signer_combo(&b, 600 * U, &ordres, T0 + 300, 600 * U);
    b.combo
        .combo(&b.user, &b.usdc, &(600 * U), &ordres, &(T0 + 300));
    assert_eq!(
        (ttl_instance(), ttl_liste(&b.vault_a.address)),
        (i0, a0),
        "aucun loyer pour l'acheteur"
    );
    // `prolonger` (extend): no signature needed. A vault not on the list is ignored.
    e.set_auths(&[]);
    let n = b.combo.prolonger(&vec![
        e,
        b.vault_a.address.clone(),
        b.vault_b.address.clone(),
        Address::generate(e),
    ]);
    assert_eq!(n, 2);
    assert_eq!(
        (
            ttl_instance(),
            ttl_liste(&b.vault_a.address),
            ttl_liste(&b.vault_b.address)
        ),
        (TTL_CIBLE, TTL_CIBLE, TTL_CIBLE)
    );
    // 25 more days (49 days after allowlisting, beyond the original 30): the allowlist entry is still alive.
    e.ledger()
        .set_sequence_number(e.ledger().sequence() + 25 * JOUR_LEDGERS);
    assert_eq!(ttl_liste(&b.vault_a.address), TTL_CIBLE - 25 * JOUR_LEDGERS);
    assert!(b.combo.vault_autorise(&b.vault_a.address));
}
