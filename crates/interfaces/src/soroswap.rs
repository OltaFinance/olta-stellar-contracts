//! Soroswap router: the subset OLTA calls. Mirrors the public ABI of
//! `contracts/router/src/lib.rs`, commit 6eade008.
//!
//! Behaviour read in the source, which sets how to call it from a contract:
//! - `swap_exact_tokens_for_tokens` calls `to.require_auth()`, then
//!   `TokenClient(path[0]).transfer(to, pair, amount_in)` where `pair = pair_for(path[0], path[1])`.
//!   The router makes this transfer call, not `to`: if `to` is a contract, it must
//!   pre-authorise it with `authorize_as_current_contract` (same pattern as DeFindex `router.rs`).
//! - Deadline refused if `ledger.timestamp() >= deadline` (error 403 DeadlineExpired).
//! - Output refused if `amounts.last < amount_out_min` (error 407 InsufficientOutputAmount).
use soroban_sdk::{contractclient, Address, Env, Vec};

#[contractclient(name = "SoroswapRouterClient")]
pub trait SoroswapRouter {
    /// Swaps an exact input amount. Returns the amounts at each step of the path.
    fn swap_exact_tokens_for_tokens(
        env: Env,
        amount_in: i128,
        amount_out_min: i128,
        path: Vec<Address>,
        to: Address,
        deadline: u64,
    ) -> Vec<i128>;

    /// Deterministic address of the pair, with no external call.
    fn router_pair_for(env: Env, token_a: Address, token_b: Address) -> Address;
}
