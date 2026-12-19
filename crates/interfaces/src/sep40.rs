//! SEP-40 (Stellar price oracle): the subset OLTA reads.
//! Reflector (Pulse, v7.1.0) and RedStone (redstone-sep-40 contract) expose the same interface.
//! Both return a timestamp in Unix seconds:
//! Reflector `prices.rs` divides by 1000; RedStone `utils.rs` divides `package_timestamp` by 1000.
use soroban_sdk::{contractclient, contracttype, Address, Env, Symbol};

/// Asset quoted by a SEP-40 oracle (Reflector `oracle/src/types.rs`).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Asset {
    /// Stellar token contract (SAC or SEP-41).
    Stellar(Address),
    /// Off-chain ticker, for example `XLM` on Reflector Pulse CEX.
    Other(Symbol),
}

/// Price and timestamp (seconds) of a SEP-40 reading.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceData {
    pub price: i128,
    pub timestamp: u64,
}

/// SEP-40 calls used by the median oracle (`oracle-median`).
#[contractclient(name = "Sep40Client")]
pub trait Sep40 {
    /// Last known price, `None` if the asset is not quoted.
    fn lastprice(env: Env, asset: Asset) -> Option<PriceData>;
    /// Number of decimals of the returned prices (Reflector: 14; RedStone: 8 by default).
    fn decimals(env: Env) -> u32;
}
