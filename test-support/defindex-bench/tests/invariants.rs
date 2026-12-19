//! Invariants of the real DeFindex vault (testnet wasm f345228d), 22 November 2026.
//!
//! Properties 1 to 3 of the pre-audit invariant set: share conservation, rounding, donation
//! attack (share inflation). Properties 5 and 6 (pause, emergency, roles): `emergency_and_roles.rs`.
//! Method: proptest (random cases, shrunk to a minimal case on failure), plus a few
//! fixed scenarios that serve as measurements.
// Loops by asset index: more readable here than zipped iterators over three arrays.
#![allow(clippy::needless_range_loop)]
extern crate std;

mod commun;

use commun::*;
use defindex_bench::{wasm_vault, ErreurVault, MINIMUM_LIQUIDITY, SHA256_VAULT};
use interfaces::defindex::Instruction;
use proptest::prelude::*;
use soroban_sdk::{testutils::Address as _, vec, Address, Bytes};

#[test]
fn le_wasm_est_celui_du_testnet() {
    let b = banc(1, false, 0);
    let h = b
        .env
        .crypto()
        .sha256(&Bytes::from_slice(&b.env, wasm_vault()));
    assert_eq!(h.to_array(), SHA256_VAULT);
    assert_eq!(b.vault.get_fees(), (0, 2_000));
    assert_eq!(b.vault.decimals(), 7);
}

// ---------------------------------------------------------------------------------------------
// Property 1: share conservation, price per share never falls, no withdrawal beyond what is owed.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Op {
    Depot(usize, i128),
    Retrait(usize, u32),
    Gain(i128),
    Don(i128),
    Investir(u32),
    Deboucler(u32),
}

fn op_un_actif() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0usize..3, 1i128..1_000_000_000_000).prop_map(|(u, m)| Op::Depot(u, m)),
        3 => (0usize..3, 1u32..=100).prop_map(|(u, p)| Op::Retrait(u, p)),
        1 => (1i128..10_000_000_000).prop_map(Op::Gain),
        1 => (1i128..10_000_000_000).prop_map(Op::Don),
        1 => (1u32..=100).prop_map(Op::Investir),
        1 => (1u32..=100).prop_map(Op::Deboucler),
    ]
}

/// Single-asset vault with a strategy (simulated yields). OLTA deposits first (`graine`, the seed) and
/// never withdraws. Three users chain deposits, withdrawals, gains, donations and investments.
fn rejouer_un_actif(graine: i128, ops: &[Op]) {
    let b = banc(1, true, 0);
    let e = &b.env;
    let j = &b.jetons[0];
    let strat = b.strategie.as_ref().unwrap();
    let olta = Address::generate(e);
    let users: std::vec::Vec<Address> = (0..3).map(|_| Address::generate(e)).collect();
    frapper(e, j, &olta, graine);
    for u in &users {
        frapper(e, j, u, 1_000_000_000_000_000);
    }
    b.vault
        .deposit(&v(e, &[graine]), &v(e, &[0]), &olta, &false);
    assert_eq!(b.vault.balance(&b.vault.address), MINIMUM_LIQUIDITY);

    let mut entrees = [0i128; 3];
    let mut sorties = [0i128; 3];
    let mut part_gains = [0i128; 3];
    let mut pps_max: i128 = 1;
    let somme_parts = |b: &Banc| -> i128 {
        users.iter().map(|u| b.vault.balance(u)).sum::<i128>()
            + b.vault.balance(&olta)
            + b.vault.balance(&b.vault.address)
    };

    for op in ops {
        let t0 = totaux(&b)[0];
        let s0 = b.vault.total_supply();
        match op.clone() {
            Op::Depot(u, m) => {
                let attendu = s0 * m / t0;
                let avant = solde(e, j, &users[u]);
                let r = b
                    .vault
                    .try_deposit(&v(e, &[m]), &v(e, &[0]), &users[u], &false);
                if attendu == 0 {
                    // Deposit too small for one share: refused, nothing moves (no silent loss).
                    assert_eq!(code(&r), Some(ErreurVault::InsufficientAmount), "{op:?}");
                    assert_eq!(solde(e, j, &users[u]), avant);
                } else {
                    let (pris, parts, _) = r.unwrap().unwrap();
                    assert_eq!(pris.get(0).unwrap(), m);
                    // Shares = floor(S × m / T): never more than the fair share.
                    assert_eq!(parts, attendu, "{op:?}");
                    entrees[u] += m;
                }
            }
            Op::Retrait(u, p) => {
                let parts = b.vault.balance(&users[u]) * p as i128 / 100;
                if parts > 0 {
                    let avant = solde(e, j, &users[u]);
                    let rendu = b.vault.withdraw(&parts, &v(e, &[0]), &users[u]);
                    let recu = solde(e, j, &users[u]) - avant;
                    // Amount = floor(T × shares / S): rounded in favour of the vault, by one unit at most.
                    assert_eq!(recu, t0 * parts / s0, "{op:?}");
                    assert_eq!(rendu.get(0).unwrap(), recu);
                    sorties[u] += recu;
                }
            }
            Op::Gain(g) | Op::Don(g) => {
                if let Op::Gain(_) = op {
                    frapper(e, j, &strat.address, g);
                    strat.gagner(&b.vault.address, &g);
                } else {
                    frapper(e, j, &b.vault.address, g);
                }
                for (i, u) in users.iter().enumerate() {
                    part_gains[i] += g * b.vault.balance(u) / s0 + 1;
                }
            }
            Op::Investir(p) => {
                let libre = b
                    .vault
                    .fetch_total_managed_funds()
                    .get(0)
                    .unwrap()
                    .idle_amount;
                let m = libre * p as i128 / 100;
                if m > 0 {
                    b.vault.rebalance(
                        &b.roles.manager,
                        &vec![e, Instruction::Invest(strat.address.clone(), m)],
                    );
                }
            }
            Op::Deboucler(p) => {
                let m = strat.balance(&b.vault.address) * p as i128 / 100;
                if m > 0 {
                    b.vault.rebalance(
                        &b.roles.manager,
                        &vec![e, Instruction::Unwind(strat.address.clone(), m)],
                    );
                }
            }
        }
        let t1 = totaux(&b)[0];
        let s1 = b.vault.total_supply();
        assert_eq!(s1, somme_parts(&b), "somme des parts != total après {op:?}");
        // Price per share never falls: T1 / S1 >= T0 / S0.
        assert!(
            t1 * s0 >= t0 * s1,
            "prix par part en baisse après {op:?} : {t0}/{s0} -> {t1}/{s1}"
        );
        pps_max = pps_max.max(t1 / s1 + 1);
    }

    // End: everyone withdraws everything. Nobody takes out more than deposits + their share of gains + the
    // rounding dust left by the others (at most one share of value per operation).
    let marge = (ops.len() as i128 + 3) * (pps_max + 1);
    for (i, u) in users.iter().enumerate() {
        let parts = b.vault.balance(u);
        if parts > 0 {
            let avant = solde(e, j, u);
            b.vault.withdraw(&parts, &v(e, &[0]), u);
            sorties[i] += solde(e, j, u) - avant;
        }
        assert!(
            sorties[i] - entrees[i] <= part_gains[i] + marge,
            "utilisateur {i} : sorti {} pour {} déposés, part des gains {}",
            sorties[i],
            entrees[i],
            part_gains[i]
        );
    }
    // OLTA, which never withdraws, has lost nothing: final price per share >= 1 (starting price).
    let t = totaux(&b)[0];
    let s = b.vault.total_supply();
    assert!(t >= s, "prix par part final sous 1 : {t}/{s}");
}

#[derive(Debug, Clone)]
enum Op2 {
    Depot(usize, i128, i128),
    Retrait(usize, u32),
    Don(usize, i128),
}

fn op_deux_actifs() -> impl Strategy<Value = Op2> {
    prop_oneof![
        3 => (0usize..3, 0i128..1_000_000_000_000, 0i128..1_000_000_000_000).prop_map(|(u, a, b)| Op2::Depot(u, a, b)),
        3 => (0usize..3, 1u32..=100).prop_map(|(u, p)| Op2::Retrait(u, p)),
        1 => (0usize..2, 1i128..10_000_000_000).prop_map(|(k, m)| Op2::Don(k, m)),
    ]
}

/// Two-asset vault without a strategy: the configuration of the stage 1 OLTA vaults.
fn rejouer_deux_actifs(graine: (i128, i128), ops: &[Op2]) {
    let b = banc(2, false, 0);
    let e = &b.env;
    let olta = Address::generate(e);
    let users: std::vec::Vec<Address> = (0..3).map(|_| Address::generate(e)).collect();
    for (k, j) in b.jetons.iter().enumerate() {
        frapper(e, j, &olta, if k == 0 { graine.0 } else { graine.1 });
        for u in &users {
            frapper(e, j, u, 1_000_000_000_000_000);
        }
    }
    b.vault
        .deposit(&v(e, &[graine.0, graine.1]), &v(e, &[0, 0]), &olta, &false);

    for op in ops {
        let t0 = totaux(&b);
        let s0 = b.vault.total_supply();
        match op.clone() {
            Op2::Depot(u, a, c) => {
                let avant: std::vec::Vec<i128> =
                    b.jetons.iter().map(|j| solde(e, j, &users[u])).collect();
                match b
                    .vault
                    .try_deposit(&v(e, &[a, c]), &v(e, &[0, 0]), &users[u], &false)
                {
                    Ok(Ok((pris, parts, _))) => {
                        for k in 0..2 {
                            let p = pris.get(k as u32).unwrap();
                            assert!(p <= [a, c][k], "pris plus que voulu {op:?}");
                            assert_eq!(avant[k] - solde(e, &b.jetons[k], &users[u]), p);
                            // Never more shares than the fair share, on any asset.
                            if t0[k] > 0 {
                                assert!(
                                    parts * t0[k] <= s0 * p,
                                    "parts au-delà du juste sur l'actif {k} : {op:?}"
                                );
                            }
                        }
                    }
                    r => {
                        let c = code(&r);
                        assert!(
                            matches!(
                                c,
                                Some(ErreurVault::InsufficientAmount)
                                    | Some(ErreurVault::NoOptimalAmounts)
                            ),
                            "refus inattendu {c:?} pour {op:?}"
                        );
                        for k in 0..2 {
                            assert_eq!(solde(e, &b.jetons[k], &users[u]), avant[k]);
                        }
                    }
                }
            }
            Op2::Retrait(u, p) => {
                let parts = b.vault.balance(&users[u]) * p as i128 / 100;
                if parts > 0 {
                    let avant: std::vec::Vec<i128> =
                        b.jetons.iter().map(|j| solde(e, j, &users[u])).collect();
                    b.vault.withdraw(&parts, &v(e, &[0, 0]), &users[u]);
                    for k in 0..2 {
                        assert_eq!(
                            solde(e, &b.jetons[k], &users[u]) - avant[k],
                            t0[k] * parts / s0,
                            "{op:?}"
                        );
                    }
                }
            }
            Op2::Don(k, m) => frapper(e, &b.jetons[k], &b.vault.address, m),
        }
        let t1 = totaux(&b);
        let s1 = b.vault.total_supply();
        let somme = users.iter().map(|u| b.vault.balance(u)).sum::<i128>()
            + b.vault.balance(&olta)
            + b.vault.balance(&b.vault.address);
        assert_eq!(s1, somme, "somme des parts != total après {op:?}");
        for k in 0..2 {
            assert!(
                t1[k] * s0 >= t0[k] * s1,
                "actif {k} : quantité par part en baisse après {op:?}"
            );
        }
    }
}

proptest! {
    #![proptest_config(config(64))]

    #[test]
    fn p1_conservation_un_actif_avec_strategie(
        graine in 10_001i128..100_000_000_000,
        ops in proptest::collection::vec(op_un_actif(), 1..25),
    ) {
        rejouer_un_actif(graine, &ops);
    }

    #[test]
    fn p1_conservation_deux_actifs_sans_strategie(
        g0 in 1_001i128..100_000_000_000,
        g1 in 1_001i128..100_000_000_000,
        ops in proptest::collection::vec(op_deux_actifs(), 1..25),
    ) {
        rejouer_deux_actifs((g0, g1), &ops);
    }
}

// ---------------------------------------------------------------------------------------------
// Property 2: rounding always favours the vault, by one unit at most; no loop extracts value.
// ---------------------------------------------------------------------------------------------

/// An attacker repeats "tiny deposit, then withdraw everything". They never end above their
/// starting balance, whatever the vault state (seed, donation that inflates the price per share).
fn boucle_minuscule(graine: i128, don: i128, montants: &[i128]) {
    let b = banc(1, false, 0);
    let e = &b.env;
    let j = &b.jetons[0];
    let olta = Address::generate(e);
    let att = Address::generate(e);
    frapper(e, j, &olta, graine);
    b.vault
        .deposit(&v(e, &[graine]), &v(e, &[0]), &olta, &false);
    if don > 0 {
        frapper(e, j, &b.vault.address, don);
    }
    let depart = 1_000_000_000_000i128;
    frapper(e, j, &att, depart);
    for &x in montants {
        let t = totaux(&b)[0];
        let s = b.vault.total_supply();
        let r = b.vault.try_deposit(&v(e, &[x]), &v(e, &[0]), &att, &false);
        if s * x / t == 0 {
            assert_eq!(code(&r), Some(ErreurVault::InsufficientAmount));
            continue;
        }
        let parts = r.unwrap().unwrap().1;
        // Rounding loss on deposit: less than one share.
        assert!(s * x - parts * t < t, "arrondi de dépôt au-delà d'une part");
        let t2 = totaux(&b)[0];
        let s2 = b.vault.total_supply();
        let avant = solde(e, j, &att);
        b.vault.withdraw(&parts, &v(e, &[0]), &att);
        let recu = solde(e, j, &att) - avant;
        // Rounding loss on withdrawal: less than one unit.
        assert!(
            t2 * parts - recu * s2 < s2,
            "arrondi de retrait au-delà d'une unité"
        );
        assert!(
            recu <= x,
            "aller-retour gagnant : {x} déposés, {recu} rendus"
        );
    }
    assert!(
        solde(e, j, &att) <= depart,
        "la boucle a extrait de la valeur"
    );
}

/// Same loop on a two-asset vault (the asset that is not fixed is rounded up).
fn boucle_minuscule_deux(graine: (i128, i128), montants: &[(i128, i128)]) {
    let b = banc(2, false, 0);
    let e = &b.env;
    let olta = Address::generate(e);
    let att = Address::generate(e);
    frapper(e, &b.jetons[0], &olta, graine.0);
    frapper(e, &b.jetons[1], &olta, graine.1);
    b.vault
        .deposit(&v(e, &[graine.0, graine.1]), &v(e, &[0, 0]), &olta, &false);
    let depart = 1_000_000_000_000i128;
    for j in &b.jetons {
        frapper(e, j, &att, depart);
    }
    for &(x, y) in montants {
        if let Ok(Ok((_, parts, _))) =
            b.vault
                .try_deposit(&v(e, &[x, y]), &v(e, &[0, 0]), &att, &false)
        {
            b.vault.withdraw(&parts, &v(e, &[0, 0]), &att);
        }
    }
    for j in &b.jetons {
        assert!(
            solde(e, j, &att) <= depart,
            "la boucle à deux actifs a extrait de la valeur"
        );
    }
}

proptest! {
    #![proptest_config(config(96))]

    #[test]
    fn p2_boucle_de_petits_depots_n_extrait_rien(
        graine in 1_001i128..1_000_000_000_000,
        don in prop_oneof![Just(0i128), 1i128..1_000_000_000_000],
        montants in proptest::collection::vec(1i128..100_000, 1..15),
    ) {
        boucle_minuscule(graine, don, &montants);
    }

    #[test]
    fn p2_boucle_deux_actifs_n_extrait_rien(
        g0 in 1_001i128..1_000_000_000_000,
        g1 in 1_001i128..1_000_000_000_000,
        montants in proptest::collection::vec((0i128..100_000, 0i128..100_000), 1..15),
    ) {
        boucle_minuscule_deux((g0, g1), &montants);
    }
}

// ---------------------------------------------------------------------------------------------
// Property 3: first depositor and share inflation through a donation.
// ---------------------------------------------------------------------------------------------

/// Result of an attack scenario, in token units (7 decimals).
#[derive(Debug)]
struct Attaque {
    victime_refusee: bool,
    perte_victime: i128,
    gain_attaquant: i128,
    prix_part_avant_victime: (i128, i128),
}

/// `graine` (seed): OLTA's initial deposit, never withdrawn (0 = no seed, the attacker is first).
/// The attacker deposits `a`, donates `don` to the vault, the victim deposits `y`, then both withdraw everything.
fn attaque_par_don(graine: i128, a: i128, don: i128, y: i128) -> Attaque {
    let b = banc(1, false, 0);
    let e = &b.env;
    let j = &b.jetons[0];
    let (olta, att, vic) = (
        Address::generate(e),
        Address::generate(e),
        Address::generate(e),
    );
    if graine > 0 {
        frapper(e, j, &olta, graine);
        b.vault
            .deposit(&v(e, &[graine]), &v(e, &[0]), &olta, &false);
    }
    frapper(e, j, &att, a + don);
    frapper(e, j, &vic, y);
    b.vault.deposit(&v(e, &[a]), &v(e, &[0]), &att, &false);
    if don > 0 {
        soroban_sdk::token::TokenClient::new(e, j).transfer(&att, &b.vault.address, &don);
    }
    let pps = (totaux(&b)[0], b.vault.total_supply());
    let r = b.vault.try_deposit(&v(e, &[y]), &v(e, &[0]), &vic, &false);
    let victime_refusee = r.is_err();
    if victime_refusee {
        assert_eq!(code(&r), Some(ErreurVault::InsufficientAmount));
    }
    for qui in [&att, &vic] {
        let parts = b.vault.balance(qui);
        if parts > 0 {
            b.vault.withdraw(&parts, &v(e, &[0]), qui);
        }
    }
    Attaque {
        victime_refusee,
        perte_victime: y - solde(e, j, &vic),
        gain_attaquant: solde(e, j, &att) - (a + don),
        prix_part_avant_victime: pps,
    }
}

proptest! {
    #![proptest_config(config(128))]

    /// Without a seed (the attacker is the first depositor): the attack never pays. The 1,000
    /// locked shares absorb 1,000 / a of the donation: the attacker loses at least as much as the victim.
    #[test]
    fn p3_sans_graine_l_attaquant_perd_toujours(
        a in 1_001i128..10_000_000_000,
        don in prop_oneof![Just(0i128), 1i128..100_000_000_000_000],
        y in 1i128..10_000_000_000_000,
    ) {
        let r = attaque_par_don(0, a, don, y);
        let (t, s) = r.prix_part_avant_victime;
        prop_assert!(r.gain_attaquant < 0, "{r:?}");
        prop_assert!(-r.gain_attaquant >= r.perte_victime, "attaque rentable ou équilibrée : {r:?}");
        // Victim's loss bounded by the value of one share (plus one rounding unit on withdrawal).
        prop_assert!(r.perte_victime <= t / s + 2, "{r:?}");
    }

    /// With the OLTA seed (deposited at creation, never withdrawn): same bound, and the donation
    /// mostly benefits the seed. Nothing pays the attacker beyond one rounding unit.
    #[test]
    fn p3_avec_graine_l_attaque_ne_rapporte_rien(
        graine in 10_000_000i128..10_000_000_000,
        a in 1i128..10_000_000_000,
        don in prop_oneof![Just(0i128), 1i128..100_000_000_000_000],
        y in 1i128..10_000_000_000_000,
    ) {
        // a must yield at least one share behind the seed (price per share = 1 at that point).
        let r = attaque_par_don(graine, a, don, y);
        let (t, s) = r.prix_part_avant_victime;
        prop_assert!(r.gain_attaquant <= 1, "{r:?}");
        prop_assert!(r.perte_victime <= t / s + 2, "{r:?}");
    }
}

/// Measurement: what the attack costs and pays, without and with the OLTA seed.
/// `cargo test -p defindex-bench --test invariants mesure_attaque_par_don -- --nocapture`
#[test]
fn mesure_attaque_par_don() {
    let y = 100 * U; // the victim deposits 100 units
    std::println!(
        "graine | a | don | victime refusée | perte victime | gain attaquant | prix par part"
    );
    for &graine in &[0i128, 100 * U] {
        for &don in &[0i128, 10 * U, 1_000 * U, 100_000 * U, 10_000_000 * U] {
            let r = attaque_par_don(graine, 1_001, don, y);
            std::println!(
                "{graine} | 1001 | {don} | {} | {} | {} | {}/{}",
                r.victime_refusee,
                r.perte_victime,
                r.gain_attaquant,
                r.prix_part_avant_victime.0,
                r.prix_part_avant_victime.1
            );
            // Without a seed, the attacker always loses; with one, they gain nothing beyond one unit.
            assert!(if graine == 0 {
                r.gain_attaquant < 0
            } else {
                r.gain_attaquant <= 1
            });
        }
    }
}

/// First deposit into a two-asset vault with a single asset: the vault stays single-asset.
/// Later deposits no longer take the second asset (zero reserve, which `utils.rs` skips).
/// The victim loses nothing (their second asset stays with them), but the basket is skewed.
#[test]
fn p3_premier_depot_d_un_seul_actif_fausse_le_panier() {
    let b = banc(2, false, 0);
    let e = &b.env;
    let (att, vic) = (Address::generate(e), Address::generate(e));
    frapper(e, &b.jetons[0], &att, 1_001);
    b.vault
        .deposit(&v(e, &[1_001, 0]), &v(e, &[0, 0]), &att, &false);
    frapper(e, &b.jetons[0], &vic, 100 * U);
    frapper(e, &b.jetons[1], &vic, 100 * U);
    let (pris, _, _) = b
        .vault
        .deposit(&v(e, &[100 * U, 100 * U]), &v(e, &[0, 0]), &vic, &false);
    assert_eq!(pris, v(e, &[100 * U, 0]));
    assert_eq!(solde(e, &b.jetons[1], &b.vault.address), 0);
    // With a minimum on the second asset, the deposit is refused instead of skewing the basket.
    let r = b
        .vault
        .try_deposit(&v(e, &[100 * U, 100 * U]), &v(e, &[0, 1]), &vic, &false);
    assert!(r.is_err());
}

/// A deposit that would yield zero shares is refused (no silent loss), but `deposit` has no
/// minimum share amount: a direct deposit can receive 1 share for a lot. The OLTA combo
/// requires a `parts_min` > 0 signed by the user (tested in `combo-router`).
#[test]
fn p3_aucun_minimum_de_parts_dans_le_depot_direct() {
    let b = banc(1, false, 0);
    let e = &b.env;
    let j = &b.jetons[0];
    let (att, vic) = (Address::generate(e), Address::generate(e));
    frapper(e, j, &att, 1_001 + 1_000 * U);
    b.vault.deposit(&v(e, &[1_001]), &v(e, &[0]), &att, &false);
    frapper(e, j, &b.vault.address, 1_000 * U);
    frapper(e, j, &vic, 19 * U / 10);
    // Price per share ≈ 1,000 U / 1,001 ≈ 0.999 U: 1.9 U yields only one share, worth ≈ 1 U, that is
    // ≈ 47% loss for the victim. The attacker left ≈ 999 U to the locked shares.
    let (_, parts, _) = b
        .vault
        .deposit(&v(e, &[19 * U / 10]), &v(e, &[0]), &vic, &false);
    assert_eq!(parts, 1);
    let rendu = b.vault.get_asset_amounts_per_shares(&parts).get(0).unwrap();
    assert!(
        rendu > 9 * U / 10 && rendu < 11 * U / 10,
        "valeur de la part : {rendu}"
    );
}
