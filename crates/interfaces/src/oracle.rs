//! Interface of the OLTA median oracle, as called by the rebalance guard
//! and by any other OLTA contract. The contract itself lives in `oracle-median`.
use soroban_sdk::{contractclient, Address, Env};

#[contractclient(name = "OracleMedianeClient")]
pub trait OracleMediane {
    /// Median price (mean of the two sources) and timestamp of the oldest reading.
    /// On refusal (stale, divergence, silent source), the call fails with an error code.
    fn price(env: Env, asset: Address) -> (i128, u64);
    /// Decimals of the prices returned by `price`.
    fn decimals(env: Env) -> u32;
}
