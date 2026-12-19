//! Mock of the `oracle-median` interface (`price`, `decimals`), used to test the rebalance guard.
//!
//! Why a mock and not the real contract: on Windows (target x86_64-pc-windows-gnu), a
//! contract crate taken as a test dependency is also linked as a DLL with testutils, and that DLL
//! exceeds 65,535 exports ("export ordinal too large"). The real pair `rebalance-guard` +
//! `oracle-median` is exercised on testnet with the real wasm builds.
use soroban_sdk::{contract, contracterror, contractimpl, contracttype, Address, Env};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ErreurOracleMediane {
    ActifInconnu = 1,
    PrixPerimeReflector = 7,
    EcartTropGrand = 10,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Prix(Address),
    Refus,
}

#[contract]
pub struct MaquetteOracleMediane;

#[contractimpl]
impl MaquetteOracleMediane {
    pub fn regler_prix(env: Env, asset: Address, prix: i128, horodatage: u64) {
        env.storage()
            .instance()
            .set(&Cle::Prix(asset), &(prix, horodatage));
    }

    /// Simulates an oracle refusal (stale, divergence, pause: an error code).
    pub fn regler_refus(env: Env, refus: Option<u32>) {
        env.storage().instance().set(&Cle::Refus, &refus);
    }

    pub fn price(env: Env, asset: Address) -> Result<(i128, u64), ErreurOracleMediane> {
        let refus: Option<u32> = env.storage().instance().get(&Cle::Refus).unwrap_or(None);
        match refus {
            Some(7) => return Err(ErreurOracleMediane::PrixPerimeReflector),
            Some(_) => return Err(ErreurOracleMediane::EcartTropGrand),
            None => {}
        }
        env.storage()
            .instance()
            .get(&Cle::Prix(asset))
            .ok_or(ErreurOracleMediane::ActifInconnu)
    }

    pub fn decimals(_env: Env) -> u32 {
        14
    }
}
