//! Properties 5 and 6 on the real DeFindex vault (wasm f345228d): pause and emergency, role rights.
//!
//! Signatures are mocked one at a time (`mock_auths` with the exact address): a call that
//! requires a role's signature fails if only another address signed. The 2-of-3 threshold of the
//! classic account cannot be modelled here (the bench does not read the thresholds of a classic
//! account): it was checked on testnet on 21 November 2026.
extern crate std;

mod commun;

use commun::*;
use defindex_bench::{ErreurVault, VaultReelClient};
use interfaces::defindex::Instruction;
use soroban_sdk::{
    testutils::{Address as _, MockAuth, MockAuthInvoke},
    vec, Address, Env, IntoVal, Val, Vec,
};

/// Vault [one asset + strategy], OLTA seed 1,000 U, user 500 U, 80% of the idle funds invested.
fn banc_place<'a>() -> (Banc<'a>, Address) {
    let b = banc(1, true, 0);
    let e = &b.env;
    let j = &b.jetons[0];
    let olta = Address::generate(e);
    let user = Address::generate(e);
    frapper(e, j, &olta, 1_000 * U);
    frapper(e, j, &user, 500 * U);
    b.vault
        .deposit(&v(e, &[1_000 * U]), &v(e, &[0]), &olta, &false);
    b.vault
        .deposit(&v(e, &[500 * U]), &v(e, &[0]), &user, &false);
    let s = b.strategie.as_ref().unwrap().address.clone();
    b.vault.rebalance(
        &b.roles.manager,
        &vec![e, Instruction::Invest(s, 1_200 * U)],
    );
    (b, user)
}

fn strat(b: &Banc) -> Address {
    b.strategie.as_ref().unwrap().address.clone()
}

/// Mocks only the signature of `qui` (who) on `vault.<fonction>(args)`.
fn signe(env: &Env, qui: &Address, vault: &VaultReelClient, fonction: &str, args: Vec<Val>) {
    env.mock_auths(&[MockAuth {
        address: qui,
        invoke: &MockAuthInvoke {
            contract: &vault.address,
            fn_name: fonction,
            args,
            sub_invokes: &[],
        },
    }]);
}

// ----- Property 5: pause and emergency -----

#[test]
fn p5_retrait_possible_strategie_en_pause_encore_investie() {
    let (b, user) = banc_place();
    let e = &b.env;
    let j = &b.jetons[0];
    b.vault.pause_strategy(&strat(&b), &b.roles.urgence);
    assert!(
        b.vault
            .get_assets()
            .get(0)
            .unwrap()
            .strategies
            .get(0)
            .unwrap()
            .paused
    );
    // Idle: 300 U; the user's withdrawal (500 U) must unwind the paused strategy.
    let parts = b.vault.balance(&user);
    let rendu = b.vault.withdraw(&parts, &v(e, &[0]), &user);
    assert_eq!(rendu.get(0).unwrap(), solde(e, j, &user));
    assert!(solde(e, j, &user) >= 500 * U - 1);
    // The rest is consistent: the seed is intact.
    assert_eq!(totaux(&b)[0], 1_000 * U);
}

#[test]
fn p5_placer_dans_une_strategie_en_pause_refuse_deposer_reste_possible() {
    let (b, user) = banc_place();
    let e = &b.env;
    b.vault.pause_strategy(&strat(&b), &b.roles.urgence);
    let r = b.vault.try_rebalance(
        &b.roles.manager,
        &vec![e, Instruction::Invest(strat(&b), U)],
    );
    assert_eq!(code(&r), Some(ErreurVault::StrategyPaused));
    // Deposit with invest = true during the pause: accepted, nothing is invested (stays idle).
    frapper(e, &b.jetons[0], &user, 10 * U);
    let investi_avant = b.strategie.as_ref().unwrap().balance(&b.vault.address);
    b.vault.deposit(&v(e, &[10 * U]), &v(e, &[0]), &user, &true);
    assert_eq!(
        b.strategie.as_ref().unwrap().balance(&b.vault.address),
        investi_avant
    );
    // Unpaused by the emergency manager; investing is possible again.
    b.vault.unpause_strategy(&strat(&b), &b.roles.urgence);
    b.vault.rebalance(
        &b.roles.manager,
        &vec![e, Instruction::Invest(strat(&b), U)],
    );
}

#[test]
fn p5_rescue_reserve_a_l_urgence_et_au_manager() {
    let (b, _) = banc_place();
    let e = &b.env;
    let s = strat(&b);
    let tiers = Address::generate(e);
    // Roles without the right, each with its own signature: refused with `Unauthorized` (130).
    for qui in [&tiers, &b.roles.rebalance, &b.roles.frais] {
        signe(
            e,
            qui,
            &b.vault,
            "rescue",
            (s.clone(), qui.clone()).into_val(e),
        );
        assert_eq!(
            code(&b.vault.try_rescue(&s, qui)),
            Some(ErreurVault::Unauthorized)
        );
    }
    // A third party posing as the emergency manager, without its signature: refused by the host.
    signe(
        e,
        &tiers,
        &b.vault,
        "rescue",
        (s.clone(), b.roles.urgence.clone()).into_val(e),
    );
    assert!(refus_hote(&b.vault.try_rescue(&s, &b.roles.urgence)));
    assert_eq!(
        b.strategie.as_ref().unwrap().balance(&b.vault.address),
        1_200 * U
    );
    // The emergency manager, with its signature: everything returns to idle and the strategy is paused.
    signe(
        e,
        &b.roles.urgence,
        &b.vault,
        "rescue",
        (s.clone(), b.roles.urgence.clone()).into_val(e),
    );
    b.vault.rescue(&s, &b.roles.urgence);
    assert_eq!(b.strategie.as_ref().unwrap().balance(&b.vault.address), 0);
    let f = b.vault.fetch_total_managed_funds().get(0).unwrap();
    assert_eq!((f.idle_amount, f.invested_amount), (1_500 * U, 0));
    assert!(
        b.vault
            .get_assets()
            .get(0)
            .unwrap()
            .strategies
            .get(0)
            .unwrap()
            .paused
    );
    // The manager also has this right (code read: `[EmergencyManager, Manager]`).
    e.mock_all_auths();
    b.vault.unpause_strategy(&s, &b.roles.manager);
    b.vault.rebalance(
        &b.roles.manager,
        &vec![e, Instruction::Invest(s.clone(), 100 * U)],
    );
    signe(
        e,
        &b.roles.manager,
        &b.vault,
        "rescue",
        (s.clone(), b.roles.manager.clone()).into_val(e),
    );
    b.vault.rescue(&s, &b.roles.manager);
}

/// Known limit (not a defect of our contracts): a broken strategy blocks any withdrawal
/// that must unwind it, and `rescue` too. Only withdrawals covered by idle funds go through.
/// The stage 1 OLTA vaults have no strategy, so this does not apply to them.
#[test]
fn p5_strategie_en_panne_bloque_les_retraits_qui_la_debouclent() {
    let (b, user) = banc_place();
    let e = &b.env;
    b.strategie.as_ref().unwrap().regler_panne(&true);
    let parts = b.vault.balance(&user);
    let r = b.vault.try_withdraw(&parts, &v(e, &[0]), &user);
    assert_eq!(code(&r), Some(ErreurVault::StrategyWithdrawError));
    // 1/5 of the user's shares ≈ 100 U, covered by the 300 U idle: goes through.
    b.vault.withdraw(&(parts / 5), &v(e, &[0]), &user);
    let r = b.vault.try_rescue(&strat(&b), &b.roles.urgence);
    assert_eq!(code(&r), Some(ErreurVault::StrategyWithdrawError));
}

// ----- Property 6: role rights (only the role's address passes `require_auth`) -----

#[test]
fn p6_rebalance_reserve_au_rebalance_manager_et_au_manager() {
    let (b, _) = banc_place();
    let e = &b.env;
    let ins = vec![e, Instruction::Unwind(strat(&b), U)];
    let tiers = Address::generate(e);
    for qui in [&tiers, &b.roles.urgence, &b.roles.frais] {
        signe(
            e,
            qui,
            &b.vault,
            "rebalance",
            (qui.clone(), ins.clone()).into_val(e),
        );
        assert_eq!(
            code(&b.vault.try_rebalance(qui, &ins)),
            Some(ErreurVault::Unauthorized)
        );
    }
    // The role's address without its signature (a third party signed instead): refused by the host.
    signe(
        e,
        &tiers,
        &b.vault,
        "rebalance",
        (b.roles.rebalance.clone(), ins.clone()).into_val(e),
    );
    assert!(refus_hote(&b.vault.try_rebalance(&b.roles.rebalance, &ins)));
    for qui in [&b.roles.rebalance, &b.roles.manager] {
        signe(
            e,
            qui,
            &b.vault,
            "rebalance",
            (qui.clone(), ins.clone()).into_val(e),
        );
        b.vault.rebalance(qui, &ins);
    }
}

#[test]
fn p6_changements_de_roles_signes_par_le_manager_seul() {
    let (b, _) = banc_place();
    let e = &b.env;
    let nouveau = Address::generate(e);
    // Signed by the new holder, by the emergency manager or by the rebalance manager: refused by the host.
    for qui in [&nouveau, &b.roles.urgence, &b.roles.rebalance] {
        signe(
            e,
            qui,
            &b.vault,
            "set_manager",
            (nouveau.clone(),).into_val(e),
        );
        assert!(refus_hote(&b.vault.try_set_manager(&nouveau)));
        signe(
            e,
            qui,
            &b.vault,
            "set_rebalance_manager",
            (nouveau.clone(),).into_val(e),
        );
        assert!(b.vault.try_set_rebalance_manager(&nouveau).is_err());
    }
    assert_eq!(b.vault.get_manager(), b.roles.manager);
    // Signed by the current manager alone (the new one does not sign; the change is immediate).
    signe(
        e,
        &b.roles.manager,
        &b.vault,
        "set_manager",
        (nouveau.clone(),).into_val(e),
    );
    b.vault.set_manager(&nouveau);
    assert_eq!(b.vault.get_manager(), nouveau);
    // The former manager has lost every right.
    let ins = vec![e, Instruction::Unwind(strat(&b), U)];
    signe(
        e,
        &b.roles.manager,
        &b.vault,
        "rebalance",
        (b.roles.manager.clone(), ins.clone()).into_val(e),
    );
    assert_eq!(
        code(&b.vault.try_rebalance(&b.roles.manager, &ins)),
        Some(ErreurVault::Unauthorized)
    );
}

#[test]
fn p6_le_retrait_n_exige_que_la_signature_du_porteur() {
    let (b, user) = banc_place();
    let e = &b.env;
    let parts = b.vault.balance(&user);
    // The manager cannot withdraw the user's shares.
    signe(
        e,
        &b.roles.manager,
        &b.vault,
        "withdraw",
        (parts, v(e, &[0]), user.clone()).into_val(e),
    );
    assert!(refus_hote(&b.vault.try_withdraw(
        &parts,
        &v(e, &[0]),
        &user
    )));
    signe(
        e,
        &user,
        &b.vault,
        "withdraw",
        (parts, v(e, &[0]), user.clone()).into_val(e),
    );
    b.vault.withdraw(&parts, &v(e, &[0]), &user);
    assert_eq!(b.vault.balance(&user), 0);
}
