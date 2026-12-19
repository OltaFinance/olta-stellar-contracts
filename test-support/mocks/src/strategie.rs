//! DeFindex strategy mock. Mirrors the public ABI of the interface in
//! `strategies/core/src/lib.rs`, commit 529f7c50; the behaviour is an independent rewrite.
//!
//! Used by the invariant tests against the real DeFindex vault wasm (crate `defindex-bench`):
//! pause, `rescue`, a withdrawal that unwinds a strategy, gains. A minimal "hodl" strategy:
//! - `deposit(amount, from)`: `from.require_auth()`, then `transfer(from, strategy, amount)`
//!   called by the strategy (the vault pre-authorises it, `vault/src/strategies.rs`);
//! - `withdraw(amount, from, to)`: `from.require_auth()`, then the strategy pays `to`;
//! - `balance(from)`: the balance held for `from`.
//!
//! Test settings: `gagner` (simulated yield; the test must mint the token to the strategy),
//! `regler_panne` (`withdraw` and `deposit` trap, like a broken strategy).
use soroban_sdk::{
    contract, contractimpl, contracttype, token::TokenClient, Address, Bytes, Env, Val, Vec,
};

#[contracttype]
#[derive(Clone)]
enum Cle {
    Actif,
    Solde(Address),
    Panne,
}

#[contract]
pub struct MaquetteStrategie;

#[contractimpl]
impl MaquetteStrategie {
    pub fn __constructor(env: Env, asset: Address, _init_args: Vec<Val>) {
        env.storage().instance().set(&Cle::Actif, &asset);
    }

    pub fn asset(env: Env) -> Address {
        env.storage().instance().get(&Cle::Actif).unwrap()
    }

    pub fn deposit(env: Env, amount: i128, from: Address) -> i128 {
        Self::verifier_panne(&env);
        from.require_auth();
        if amount <= 0 {
            panic!("montant invalide");
        }
        TokenClient::new(&env, &Self::asset(env.clone())).transfer(
            &from,
            env.current_contract_address(),
            &amount,
        );
        let s = Self::balance(env.clone(), from.clone()) + amount;
        env.storage().instance().set(&Cle::Solde(from), &s);
        s
    }

    pub fn harvest(_env: Env, from: Address, _data: Option<Bytes>) {
        from.require_auth();
    }

    pub fn balance(env: Env, from: Address) -> i128 {
        env.storage().instance().get(&Cle::Solde(from)).unwrap_or(0)
    }

    pub fn withdraw(env: Env, amount: i128, from: Address, to: Address) -> i128 {
        Self::verifier_panne(&env);
        from.require_auth();
        let s = Self::balance(env.clone(), from.clone());
        if amount <= 0 || amount > s {
            panic!("retrait invalide");
        }
        env.storage()
            .instance()
            .set(&Cle::Solde(from), &(s - amount));
        TokenClient::new(&env, &Self::asset(env.clone())).transfer(
            &env.current_contract_address(),
            &to,
            &amount,
        );
        s - amount
    }

    // ----- Test settings -----

    /// Simulated yield: the balance of `from` grows by `montant` (the test mints the token to the strategy).
    pub fn gagner(env: Env, from: Address, montant: i128) {
        let s = Self::balance(env.clone(), from.clone()) + montant;
        env.storage().instance().set(&Cle::Solde(from), &s);
    }

    pub fn regler_panne(env: Env, panne: bool) {
        env.storage().instance().set(&Cle::Panne, &panne);
    }
}

impl MaquetteStrategie {
    fn verifier_panne(env: &Env) {
        if env.storage().instance().get(&Cle::Panne).unwrap_or(false) {
            panic!("stratégie en panne (simulée)");
        }
    }
}
