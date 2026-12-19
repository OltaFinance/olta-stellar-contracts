//! Properties 5 and 7 of the pre-audit invariant list (22 November 2026), tested against the **real**
//! DeFindex vault (testnet wasm f345228d, crate `defindex-bench`). Router and pair: Soroswap mocks.
//!
//! Property 7: all or nothing on any failing leg, no token left in the combo,
//! leftover threshold respected, leg cap, deadline. Also, the combo's amount computation
//! equals the real vault's (otherwise the exact-amount authorization breaks and the combo fails).
//! Only the user's signature is mocked (`mock_auths`, exact tree): the combo's authorizations
//! towards the vault and the tokens are real.
extern crate std;

use super::*;
use defindex_bench::{actif_seul, creer_vault, ErreurVault, Roles, VaultReelClient};
use interfaces::defindex::{AssetStrategySet, Instruction, Strategy as StrategieDefindex};
use mocks::paire::MaquettePaire;
use mocks::routeur::{MaquetteRouteur, MaquetteRouteurClient};
use mocks::strategie::{MaquetteStrategie, MaquetteStrategieClient};
use proptest::prelude::*;
use proptest::test_runner::Config;
use soroban_sdk::{
    testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    vec, Address, Env, IntoVal, String, Val, Vec,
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
    user: Address,
    usdc: Address,
    xlm: Address,
    eurc: Address,
    paire: Address,
    routeur: MaquetteRouteurClient<'a>,
    va: VaultReelClient<'a>,
    vb: VaultReelClient<'a>,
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

fn roles(env: &Env) -> (Roles, Address) {
    let m = Address::generate(env);
    (
        Roles {
            urgence: m.clone(),
            frais: m.clone(),
            manager: m.clone(),
            rebalance: m.clone(),
        },
        m,
    )
}

/// Real vault A = [XLM, USDC], real vault B = [XLM, EURC], OLTA seed deposits. Rates USDC→XLM `rx`/10,
/// USDC→EURC `re`/10. Both vaults are on the `combo` allowlist.
fn banc<'a>(graine_a: (i128, i128), graine_b: (i128, i128), rx: i128, re: i128) -> Banc<'a> {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let (usdc, xlm, eurc) = (jeton(&env), jeton(&env), jeton(&env));
    let paire = env.register(MaquettePaire, ());
    let routeur =
        MaquetteRouteurClient::new(&env, &env.register(MaquetteRouteur, (paire.clone(),)));
    routeur.regler_taux(&usdc, &xlm, &rx, &10);
    routeur.regler_taux(&usdc, &eurc, &re, &10);
    for j in [&usdc, &xlm, &eurc] {
        frapper(&env, j, &paire, 1_000_000_000 * U);
    }
    let (r, _) = roles(&env);
    let prot = Address::generate(&env);
    let va = VaultReelClient::new(
        &env,
        &creer_vault(
            &env,
            vec![&env, actif_seul(&env, &xlm), actif_seul(&env, &usdc)],
            &r,
            &routeur.address,
            0,
            &prot,
        ),
    );
    let vb = VaultReelClient::new(
        &env,
        &creer_vault(
            &env,
            vec![&env, actif_seul(&env, &xlm), actif_seul(&env, &eurc)],
            &r,
            &routeur.address,
            0,
            &prot,
        ),
    );
    let olta = Address::generate(&env);
    for (j, m) in [
        (&xlm, graine_a.0 + graine_b.0),
        (&usdc, graine_a.1),
        (&eurc, graine_b.1),
    ] {
        frapper(&env, j, &olta, m);
    }
    va.deposit(
        &vec![&env, graine_a.0, graine_a.1],
        &vec![&env, 0, 0],
        &olta,
        &false,
    );
    vb.deposit(
        &vec![&env, graine_b.0, graine_b.1],
        &vec![&env, 0, 0],
        &olta,
        &false,
    );
    let admin = Address::generate(&env);
    let combo = ComboRouteurClient::new(
        &env,
        &env.register(ComboRouteur, (admin, routeur.address.clone())),
    );
    combo.autoriser_vault(&va.address, &true);
    combo.autoriser_vault(&vb.address, &true);
    let user = Address::generate(&env);
    frapper(&env, &usdc, &user, 1_000_000 * U);
    env.set_auths(&[]);
    env.cost_estimate().budget().reset_unlimited();
    Banc {
        env,
        user,
        usdc,
        xlm,
        eurc,
        paire,
        routeur,
        va,
        vb,
        combo,
    }
}

fn vecteur(env: &Env, xs: &[i128]) -> Vec<i128> {
    let mut v = Vec::new(env);
    for x in xs {
        v.push_back(*x);
    }
    v
}

fn chemin(env: &Env, c: &[&Address]) -> Vec<Address> {
    let mut v = Vec::new(env);
    for a in c {
        v.push_back((*a).clone());
    }
    v
}

fn signer(b: &Banc, total: i128, ordres: &Vec<OrdreVault>, echeance: u64) {
    let e = &b.env;
    let transfert = MockAuthInvoke {
        contract: &b.usdc,
        fn_name: "transfer",
        args: (b.user.clone(), b.combo.address.clone(), total).into_val(e),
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

/// All balances that matter: user, combo, vaults, pair. Shares and total shares.
fn photo(b: &Banc) -> std::vec::Vec<i128> {
    let e = &b.env;
    let mut v = std::vec::Vec::new();
    for qui in [
        &b.user,
        &b.combo.address,
        &b.va.address,
        &b.vb.address,
        &b.paire,
    ] {
        for j in [&b.usdc, &b.xlm, &b.eurc] {
            v.push(solde(e, j, qui));
        }
    }
    for vault in [&b.va, &b.vb] {
        v.push(vault.balance(&b.user));
        v.push(vault.balance(&b.combo.address));
        v.push(vault.total_supply());
    }
    v
}

/// Independent model of the two-asset DeFindex deposit (`utils.rs`), used to predict success.
fn modele_depot(r: [i128; 2], v: [i128; 2], s: i128) -> Option<([i128; 2], i128)> {
    for i in 0..2 {
        if r[i] == 0 {
            continue;
        }
        if v[i] == 0 {
            return None;
        }
        let j = 1 - i;
        let oj = if r[j] == 0 {
            0
        } else {
            (r[j] * v[i] + r[i] - 1) / r[i]
        };
        if r[j] != 0 && oj > v[j] {
            continue;
        }
        let mut a = [0; 2];
        a[i] = v[i];
        a[j] = oj;
        return Some((a, s * v[i] / r[i]));
    }
    None
}

#[derive(Debug, Clone)]
struct CasCombo {
    graine_a: (i128, i128),
    graine_b: (i128, i128),
    rx: i128,
    re: i128,
    ta: i128,
    tb: i128,
    /// Share of each leg swapped into XLM, in per mille.
    fa: i128,
    fb: i128,
    /// Accepted slippage on the quote, in basis points. `None` = minimum output above the quote.
    glissement: Option<i128>,
    /// Minimum shares factor in per mille of the model. Above 1,000 = more than the vault will give.
    parts_pm: i128,
    seuils: [i128; 4],
    triche: bool,
    echeance: i64,
}

fn cas_combo() -> impl Strategy<Value = CasCombo> {
    (
        (
            (10_000i128..100_000_000_000, 10_000i128..100_000_000_000),
            (10_000i128..100_000_000_000, 10_000i128..100_000_000_000),
        ),
        (10i128..100, 5i128..15),
        (U..1_000 * U, U..1_000 * U),
        (1i128..1_000, 1i128..1_000),
        prop_oneof![8 => (0i128..300).prop_map(Some), 1 => Just(None)],
        prop_oneof![9 => 1i128..=1_000, 1 => 1_001i128..2_000],
        proptest::array::uniform4(prop_oneof![
            Just(0i128),
            0i128..1_000_000,
            Just(i128::MAX / 4)
        ]),
        prop::bool::weighted(0.08),
        prop_oneof![1 => -100i64..=0, 8 => 1i64..=3_600, 1 => 3_601i64..10_000],
    )
        .prop_map(
            |(
                (graine_a, graine_b),
                (rx, re),
                (ta, tb),
                (fa, fb),
                glissement,
                parts_pm,
                seuils,
                triche,
                echeance,
            )| CasCombo {
                graine_a,
                graine_b,
                rx,
                re,
                ta,
                tb,
                fa,
                fb,
                glissement,
                parts_pm,
                seuils,
                triche,
                echeance,
            },
        )
}

fn jouer_combo(c: &CasCombo) {
    let b = banc(c.graine_a, c.graine_b, c.rx, c.re);
    let e = &b.env;
    // Legs: A = [USDC→XLM, USDC direct], B = [USDC→XLM, USDC→EURC].
    let a_x = c.ta * c.fa / 1_000;
    let a_u = c.ta - a_x;
    let b_x = c.tb * c.fb / 1_000;
    let b_e = c.tb - b_x;
    let q = |m: i128, num: i128| m * num / 10;
    let (qa_x, qb_x, qb_e) = (q(a_x, c.rx), q(b_x, c.rx), q(b_e, c.re));
    let min = |quote: i128| match c.glissement {
        Some(g) => (quote * (10_000 - g) / 10_000).max(1),
        None => quote + 1,
    };
    let ra = [c.graine_a.0, c.graine_a.1];
    let rb = [c.graine_b.0, c.graine_b.1];
    let ma = modele_depot(ra, [qa_x, a_u], b.va.total_supply());
    let mb = modele_depot(rb, [qb_x, qb_e], b.vb.total_supply());
    // Minimum shares: a fraction of the model (passes), or strictly more than the model (must fail).
    let pmin = |m: &Option<([i128; 2], i128)>| match m {
        Some((_, p)) if c.parts_pm <= 1_000 => (p * c.parts_pm / 1_000).max(1),
        Some((_, p)) => p + 1 + p * (c.parts_pm - 1_000) / 1_000,
        None => 1,
    };
    let ordres = vec![
        e,
        OrdreVault {
            vault: b.va.address.clone(),
            montant_entree: c.ta,
            swaps: vec![
                e,
                SwapActif {
                    chemin: chemin(e, &[&b.usdc, &b.xlm]),
                    montant_entree: a_x,
                    sortie_min: min(qa_x),
                    reliquat_max_au_vault: c.seuils[0],
                },
                SwapActif {
                    chemin: chemin(e, &[&b.usdc]),
                    montant_entree: a_u,
                    sortie_min: 0,
                    reliquat_max_au_vault: c.seuils[1],
                },
            ],
            parts_min: pmin(&ma),
        },
        OrdreVault {
            vault: b.vb.address.clone(),
            montant_entree: c.tb,
            swaps: vec![
                e,
                SwapActif {
                    chemin: chemin(e, &[&b.usdc, &b.xlm]),
                    montant_entree: b_x,
                    sortie_min: min(qb_x),
                    reliquat_max_au_vault: c.seuils[2],
                },
                SwapActif {
                    chemin: chemin(e, &[&b.usdc, &b.eurc]),
                    montant_entree: b_e,
                    sortie_min: min(qb_e),
                    reliquat_max_au_vault: c.seuils[3],
                },
            ],
            parts_min: pmin(&mb),
        },
    ];
    if c.triche {
        b.routeur.regler_triche(&true);
    }
    let echeance = (T0 as i64 + c.echeance) as u64;
    let total = c.ta + c.tb;
    let avant = photo(&b);
    signer(&b, total, &ordres, echeance);
    let r = b
        .combo
        .try_combo(&b.user, &b.usdc, &total, &ordres, &echeance);

    // Success is expected if and only if no failure condition is set and the vault model
    // gives at least one share in each vault.
    let parts_ok =
        |m: &Option<([i128; 2], i128)>| m.map(|x| x.1 >= 1 && c.parts_pm <= 1_000).unwrap_or(false);
    let jambes_nulles = a_x == 0 || a_u == 0 || b_x == 0 || b_e == 0;
    let attendu_ok = c.echeance >= 1
        && c.echeance <= 3_600
        && !c.triche
        && c.glissement.is_some()
        && !jambes_nulles
        && parts_ok(&ma)
        && parts_ok(&mb);

    match r {
        Ok(Ok(res)) => {
            assert!(attendu_ok || jambes_nulles, "succès inattendu : {c:?}");
            let apres = photo(&b);
            // The combo keeps nothing: every token and every share balance is back to zero.
            for k in [3, 4, 5, 16, 19] {
                assert_eq!(apres[k], 0, "solde {k} du combo non nul : {c:?}");
            }
            // The user pays exactly the signed total, in USDC, and nothing else.
            let reliquat_rendu = |res: &ResultatVault, i: u32| {
                res.reliquats.get(i).unwrap() - res.laisses_au_vault.get(i).unwrap()
            };
            let (ra_, rb_) = (res.get(0).unwrap(), res.get(1).unwrap());
            assert_eq!(
                avant[0] - apres[0],
                total - reliquat_rendu(&ra_, 1),
                "USDC débité : {c:?}"
            );
            assert_eq!(
                apres[1] - avant[1],
                reliquat_rendu(&ra_, 0) + reliquat_rendu(&rb_, 0),
                "XLM rendu : {c:?}"
            );
            assert_eq!(
                apres[2] - avant[2],
                reliquat_rendu(&rb_, 1),
                "EURC rendu : {c:?}"
            );
            // Shares received = shares measured, at least the signed minimum. Amounts = vault model.
            for (k, (resv, ordre, m)) in [
                (&ra_, ordres.get(0).unwrap(), ma),
                (&rb_, ordres.get(1).unwrap(), mb),
            ]
            .into_iter()
            .enumerate()
            {
                assert!(resv.parts >= ordre.parts_min);
                assert_eq!(apres[15 + 3 * k] - avant[15 + 3 * k], resv.parts);
                if let Some((a, _)) = m {
                    assert_eq!(
                        resv.deposes,
                        vec![e, a[0], a[1]],
                        "montants déposés != modèle DeFindex : {c:?}"
                    );
                }
                for i in 0..2u32 {
                    let rel = resv.reliquats.get(i).unwrap();
                    let laisse = resv.laisses_au_vault.get(i).unwrap();
                    let seuil = ordre.swaps.get(i).unwrap().reliquat_max_au_vault;
                    assert!(rel >= 0);
                    // Signed threshold respected: at or below it, left to the vault. Above it, returned.
                    assert_eq!(
                        laisse,
                        if rel > 0 && rel <= seuil { rel } else { 0 },
                        "seuil de reliquat : {c:?}"
                    );
                }
            }
        }
        _ => {
            assert!(!attendu_ok, "échec inattendu {r:?} : {c:?}");
            // All or nothing: no balance moved.
            assert_eq!(photo(&b), avant, "échec partiel : {c:?}");
        }
    }
}

proptest! {
    #![proptest_config(config(96))]

    #[test]
    fn p7_combo_tout_ou_rien_contre_le_vrai_vault(c in cas_combo()) {
        jouer_combo(&c);
    }

    /// The combo's amount computation (`montants_depot`) matches the real vault: for any reserves,
    /// total shares and desired amounts (including an asset with zero reserve), the vault
    /// takes exactly what the combo predicted, or rejects when the combo predicts a rejection.
    #[test]
    fn p7_montants_du_combo_egaux_a_ceux_du_vault_reel(
        graine in (prop_oneof![Just(0i128), 1i128..10_000_000_000], prop_oneof![Just(0i128), 1i128..10_000_000_000], prop_oneof![Just(0i128), 1i128..10_000_000_000]),
        dons in (0i128..10_000_000_000, 0i128..10_000_000_000, 0i128..10_000_000_000),
        voulus in (0i128..10_000_000_000, 0i128..10_000_000_000, 0i128..10_000_000_000),
        trois in any::<bool>(),
    ) {
        let env = Env::default();
        env.ledger().set_timestamp(T0);
        env.mock_all_auths();
        let n = if trois { 3 } else { 2 };
        let jetons: std::vec::Vec<Address> = (0..n).map(|_| jeton(&env)).collect();
        let (r, _) = roles(&env);
        let mut actifs: Vec<AssetStrategySet> = Vec::new(&env);
        for j in &jetons {
            actifs.push_back(actif_seul(&env, j));
        }
        let vault = VaultReelClient::new(&env, &creer_vault(&env, actifs, &r, &Address::generate(&env), 0, &Address::generate(&env)));
        let g = [graine.0, graine.1, graine.2];
        let d = [dons.0, dons.1, dons.2];
        let w = [voulus.0, voulus.1, voulus.2];
        let olta = Address::generate(&env);
        let user = Address::generate(&env);
        let somme_graine: i128 = g[..n].iter().sum();
        if somme_graine > 1_000 {
            for k in 0..n {
                frapper(&env, &jetons[k], &olta, g[k]);
            }
            vault.deposit(&vecteur(&env, &g[..n]), &vecteur(&env, &[0, 0, 0][..n]), &olta, &false);
            for k in 0..n {
                frapper(&env, &jetons[k], &vault.address, d[k]);
            }
        }
        env.cost_estimate().budget().reset_unlimited();
        let fonds: std::vec::Vec<i128> = vault.fetch_total_managed_funds().iter().map(|f| f.total_amount).collect();
        let fonds = vecteur(&env, &fonds);
        let vv = vecteur(&env, &w[..n]);
        let zero = vecteur(&env, &[0, 0, 0][..n]);
        let prevu = montants_depot(&env, &fonds, &vv, vault.total_supply());
        for k in 0..n {
            frapper(&env, &jetons[k], &user, w[k]);
        }
        let s0 = vault.total_supply();
        let reel = vault.try_deposit(&vv, &zero, &user, &false);
        match (prevu, reel) {
            (Ok((a, parts)), Ok(Ok((pris, emises, _)))) => {
                prop_assert_eq!(a, pris);
                // First deposit: the vault keeps 1,000 shares. The combo measures shares by balance.
                let attendu = if s0 == 0 { parts - 1_000 } else { parts };
                prop_assert_eq!(vault.balance(&user), attendu);
                prop_assert!(emises == parts);
            }
            (Ok((a, parts)), Err(Ok(e))) => {
                // The combo predicts a deposit the vault rejects: only when it would mint too few shares.
                prop_assert!(e == ErreurVault::InsufficientAmount, "{a:?} {parts} {e:?}");
                prop_assert!(parts <= 0 || (s0 == 0 && parts <= 1_000));
            }
            (Err(_), Ok(Ok((pris, _, _)))) => {
                prop_assert!(false, "le combo refuse un dépôt que le vault accepte : {pris:?}");
            }
            (Err(_), _) => {}
            (p, r) => prop_assert!(false, "cas non prévu : {p:?} / {r:?}"),
        }
    }

    /// Leg cap: `TropDeJambes` (too many legs) if and only if the total legs exceed 15.
    #[test]
    fn p7_plafond_de_jambes_exact(
        longueurs in proptest::collection::vec(proptest::collection::vec(1u32..=4, 1..=8), 1..=5),
    ) {
        let env = Env::default();
        env.ledger().set_timestamp(T0);
        env.mock_all_auths();
        let usdc = jeton(&env);
        let combo = ComboRouteurClient::new(&env, &env.register(ComboRouteur, (Address::generate(&env), Address::generate(&env))));
        let mut ordres = Vec::new(&env);
        let mut jambes = 0u32;
        let mut total = 0i128;
        let mut premier_depassement = false;
        for vault_l in &longueurs {
            let vault = Address::generate(&env);
            combo.autoriser_vault(&vault, &true);
            let mut swaps = Vec::new(&env);
            for &l in vault_l {
                let mut c = vec![&env, usdc.clone()];
                for _ in 1..l {
                    c.push_back(Address::generate(&env));
                }
                swaps.push_back(SwapActif { chemin: c, montant_entree: U, sortie_min: 1, reliquat_max_au_vault: 0 });
                total += U;
                jambes += if l > 2 { l - 1 } else { 1 };
                premier_depassement |= jambes > MAX_JAMBES;
            }
            ordres.push_back(OrdreVaultMulti { vault, swaps, parts_min: 1 });
        }
        let paiements = vec![&env, Paiement { jeton: usdc.clone(), montant: total }];
        let user = Address::generate(&env);
        let r = combo.try_combo_multi(&user, &paiements, &ordres, &(T0 + 60));
        let trop = matches!(r, Err(Ok(Erreur::TropDeJambes)));
        prop_assert_eq!(trop, premier_depassement, "jambes {} : {:?}", jambes, r);
    }
}

/// Inflation (property 3) seen from the combo: a donation that inflates the price per share between
/// simulation and submission makes the combo fail on `parts_min`. Nothing moves.
#[test]
fn p3_p7_don_avant_le_combo_refuse_par_parts_min() {
    let b = banc((1_001, 0), (500 * U, 100 * U), 50, 9);
    let e = &b.env;
    // Vault A holds only 1,001 units of XLM (USDC at zero): a donation of 1,000 XLM inflates its share price.
    let ordres = |parts_min: i128| {
        vec![
            e,
            OrdreVault {
                vault: b.va.address.clone(),
                montant_entree: 10 * U,
                swaps: vec![
                    e,
                    SwapActif {
                        chemin: chemin(e, &[&b.usdc, &b.xlm]),
                        montant_entree: 10 * U,
                        sortie_min: 49 * U,
                        reliquat_max_au_vault: 0,
                    },
                    SwapActif {
                        chemin: chemin(e, &[&b.usdc]),
                        montant_entree: 0,
                        sortie_min: 0,
                        reliquat_max_au_vault: 0,
                    },
                ],
                parts_min,
            },
        ]
    };
    // Simulation: 50 XLM would give 1001 × 50 U / 1001 = 50 U of shares.
    let attendu = 1_001 * 50 * U / 1_001;
    let donateur = Address::generate(e);
    e.mock_all_auths();
    frapper(e, &b.xlm, &donateur, 1_000 * U);
    TokenClient::new(e, &b.xlm).transfer(&donateur, &b.va.address, &(1_000 * U));
    let o = ordres(attendu * 99 / 100);
    let avant = photo(&b);
    signer(&b, 10 * U, &o, T0 + 60);
    assert_eq!(
        match b
            .combo
            .try_combo(&b.user, &b.usdc, &(10 * U), &o, &(T0 + 60))
        {
            Err(Ok(e)) => Some(e),
            _ => None,
        },
        Some(Erreur::PartsInsuffisantes)
    );
    assert_eq!(photo(&b), avant);
}

/// Property 5 on the OLTA side: a paused combo (or a paused oracle) never blocks a direct
/// withdrawal from the vault. The DeFindex withdrawal reads neither the combo nor the oracle.
#[test]
fn p5_combo_en_pause_le_retrait_direct_reste_possible() {
    let b = banc((500 * U, 100 * U), (500 * U, 90 * U), 50, 9);
    let e = &b.env;
    let o = vec![
        e,
        OrdreVault {
            vault: b.va.address.clone(),
            montant_entree: 20 * U,
            swaps: vec![
                e,
                SwapActif {
                    chemin: chemin(e, &[&b.usdc, &b.xlm]),
                    montant_entree: 10 * U,
                    sortie_min: 49 * U,
                    reliquat_max_au_vault: 0,
                },
                SwapActif {
                    chemin: chemin(e, &[&b.usdc]),
                    montant_entree: 10 * U,
                    sortie_min: 0,
                    reliquat_max_au_vault: 0,
                },
            ],
            parts_min: 1,
        },
    ];
    signer(&b, 20 * U, &o, T0 + 60);
    b.combo.combo(&b.user, &b.usdc, &(20 * U), &o, &(T0 + 60));
    e.mock_all_auths();
    b.combo.set_pause(&true);
    let parts = b.va.balance(&b.user);
    assert!(parts > 0);
    e.mock_auths(&[MockAuth {
        address: &b.user,
        invoke: &MockAuthInvoke {
            contract: &b.va.address,
            fn_name: "withdraw",
            args: (parts, vec![e, 0i128, 0i128], b.user.clone()).into_val(e),
            sub_invokes: &[],
        },
    }]);
    b.va.withdraw(&parts, &vec![e, 0, 0], &b.user);
    assert_eq!(b.va.balance(&b.user), 0);
}

/// A combo assumption made visible (audit point): a two-asset vault where one strategy has
/// gains not yet locked and `vault_fee` > 0. The DeFindex deposit locks fees before
/// computing (`fetch_total_managed_funds(true)`), while the public view read by the combo does not
/// (`false`). The amounts diverge: the exact-amount authorization breaks, the combo fails and nothing
/// moves (a safe failure, not a loss). It passes again after `report` then `lock_fees` (manager), or after
/// any direct deposit or withdrawal, until the next gain. With a strategy that earns on
/// every ledger (Blend), the combo would almost always fail. With `vault_fee` = 0 (OLTA rule:
/// no fee), both views always match: the same scenario passes on the first try.
#[test]
fn p7_gains_non_verrouilles_avec_frais_le_combo_echoue_sans_perte() {
    assert!(
        !scenario_gains_non_verrouilles(1_000),
        "vault_fee 10 % : le combo devait échouer"
    );
    assert!(
        scenario_gains_non_verrouilles(0),
        "vault_fee 0 : le combo devait passer"
    );
}

/// Returns true if the first combo passes. Otherwise checks the failure without loss, then the recovery.
fn scenario_gains_non_verrouilles(vault_fee: u32) -> bool {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let (usdc, xlm) = (jeton(&env), jeton(&env));
    let paire = env.register(MaquettePaire, ());
    let routeur =
        MaquetteRouteurClient::new(&env, &env.register(MaquetteRouteur, (paire.clone(),)));
    routeur.regler_taux(&usdc, &xlm, &50, &10);
    frapper(&env, &xlm, &paire, 1_000_000 * U);
    let s = env.register(MaquetteStrategie, (xlm.clone(), Vec::<Val>::new(&env)));
    let strat = MaquetteStrategieClient::new(&env, &s);
    let (r, manager) = roles(&env);
    let actifs = vec![
        &env,
        AssetStrategySet {
            address: xlm.clone(),
            strategies: vec![
                &env,
                StrategieDefindex {
                    address: s.clone(),
                    name: String::from_str(&env, "m"),
                    paused: false,
                },
            ],
        },
        actif_seul(&env, &usdc),
    ];
    let vault = VaultReelClient::new(
        &env,
        &creer_vault(
            &env,
            actifs,
            &r,
            &routeur.address,
            vault_fee,
            &Address::generate(&env),
        ),
    );
    let olta = Address::generate(&env);
    frapper(&env, &xlm, &olta, 5_000 * U);
    frapper(&env, &usdc, &olta, 1_000 * U);
    vault.deposit(
        &vec![&env, 5_000 * U, 1_000 * U],
        &vec![&env, 0, 0],
        &olta,
        &false,
    );
    vault.rebalance(
        &manager,
        &vec![&env, Instruction::Invest(s.clone(), 4_000 * U)],
    );
    // Gain of 400 XLM in the strategy, not yet locked (10% vault fee = 40 XLM).
    frapper(&env, &xlm, &s, 400 * U);
    strat.gagner(&vault.address, &(400 * U));
    let combo = ComboRouteurClient::new(
        &env,
        &env.register(
            ComboRouteur,
            (Address::generate(&env), routeur.address.clone()),
        ),
    );
    combo.autoriser_vault(&vault.address, &true);
    let user = Address::generate(&env);
    frapper(&env, &usdc, &user, 100 * U);
    env.set_auths(&[]);
    env.cost_estimate().budget().reset_unlimited();
    let o = vec![
        &env,
        OrdreVault {
            vault: vault.address.clone(),
            montant_entree: 40 * U,
            swaps: vec![
                &env,
                SwapActif {
                    chemin: chemin(&env, &[&usdc, &xlm]),
                    montant_entree: 30 * U,
                    sortie_min: 149 * U,
                    reliquat_max_au_vault: 0,
                },
                SwapActif {
                    chemin: chemin(&env, &[&usdc]),
                    montant_entree: 10 * U,
                    sortie_min: 0,
                    reliquat_max_au_vault: 0,
                },
            ],
            parts_min: 1,
        },
    ];
    let signe = |env: &Env| {
        let transfert = MockAuthInvoke {
            contract: &usdc,
            fn_name: "transfer",
            args: (user.clone(), combo.address.clone(), 40 * U).into_val(env),
            sub_invokes: &[],
        };
        let racine = MockAuthInvoke {
            contract: &combo.address,
            fn_name: "combo",
            args: (user.clone(), usdc.clone(), 40 * U, o.clone(), T0 + 60).into_val(env),
            sub_invokes: core::slice::from_ref(&transfert),
        };
        env.mock_auths(&[MockAuth {
            address: &user,
            invoke: &racine,
        }]);
    };
    let avant = (
        solde(&env, &usdc, &user),
        vault.total_supply(),
        solde(&env, &xlm, &combo.address),
        solde(&env, &usdc, &combo.address),
    );
    signe(&env);
    let r = combo.try_combo(&user, &usdc, &(40 * U), &o, &(T0 + 60));
    if r.is_ok() {
        return true;
    }
    assert!(matches!(r, Err(Ok(_)) | Err(Err(_))));
    assert_eq!(
        (
            solde(&env, &usdc, &user),
            vault.total_supply(),
            solde(&env, &xlm, &combo.address),
            solde(&env, &usdc, &combo.address)
        ),
        avant
    );
    // Gains reported then locked by the manager: the public view and the deposit match again.
    env.mock_all_auths();
    vault.report();
    vault.lock_fees(&None);
    signe(&env);
    combo.combo(&user, &usdc, &(40 * U), &o, &(T0 + 60));
    assert!(vault.balance(&user) > 0);
    false
}
