//! SEP-40 oracle mock (Reflector or RedStone): settable prices and decimals, simulated outage.
use soroban_sdk::{contract, contractimpl, contracttype, Address, Env, Symbol};

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Asset {
    Stellar(Address),
    Other(Symbol),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceData {
    pub price: i128,
    pub timestamp: u64,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Decimales,
    Prix(Asset),
    Panne,
}

#[contract]
pub struct MaquetteOracle;

#[contractimpl]
impl MaquetteOracle {
    pub fn __constructor(env: Env, decimales: u32) {
        env.storage().instance().set(&Cle::Decimales, &decimales);
        env.storage().instance().set(&Cle::Panne, &false);
    }

    pub fn regler_prix(env: Env, asset: Asset, price: i128, timestamp: u64) {
        env.storage()
            .instance()
            .set(&Cle::Prix(asset), &PriceData { price, timestamp });
    }

    pub fn retirer_prix(env: Env, asset: Asset) {
        env.storage().instance().remove(&Cle::Prix(asset));
    }

    pub fn regler_decimales(env: Env, decimales: u32) {
        env.storage().instance().set(&Cle::Decimales, &decimales);
    }

    /// Outage: `lastprice` and `decimals` fail (the contract traps).
    pub fn regler_panne(env: Env, panne: bool) {
        env.storage().instance().set(&Cle::Panne, &panne);
    }

    pub fn lastprice(env: Env, asset: Asset) -> Option<PriceData> {
        Self::verifier_panne(&env);
        env.storage().instance().get(&Cle::Prix(asset))
    }

    pub fn decimals(env: Env) -> u32 {
        Self::verifier_panne(&env);
        env.storage().instance().get(&Cle::Decimales).unwrap()
    }
}

impl MaquetteOracle {
    fn verifier_panne(env: &Env) {
        let panne: bool = env.storage().instance().get(&Cle::Panne).unwrap_or(false);
        if panne {
            panic!("panne simulée de l'oracle");
        }
    }
}
