//! DeFindex vault: the subset OLTA calls.
//! Mirrors the public ABI of github.com/defindex-io/stellar-contracts commit 529f7c50,
//! `vault/src/` and `common/src/models.rs`. No DeFindex source is included here.
//!
//! Behaviour read in the source, which shapes the design of the combo and the guard:
//! - `deposit` calls `from.require_auth()`, then for each asset with a positive amount
//!   `TokenClient(asset).transfer(from, vault, amount)`. The vault makes this transfer call:
//!   if `from` is a contract, it must pre-authorise it with the exact amount.
//! - The amounts taken are computed by the vault (`utils.rs`,
//!   `calculate_deposit_amounts_and_shares_to_mint`): rounded up for the assets that are not
//!   fixed, and the first fixed asset that is valid in asset order wins. Shares are minted to `from`.
//! - `rebalance(caller, instructions)` requires `caller` to be the RebalanceManager or the Manager,
//!   then calls `caller.require_auth()` (`access.rs`, `require_any_role`). A contract can hold this role:
//!   its `require_auth` is satisfied when it is the direct caller of the vault.
//! - The vault is also the SEP-41 share token (`token/contract.rs`): `balance`, `transfer`,
//!   `total_supply`, 7 decimals.
use soroban_sdk::{contractclient, contracttype, Address, Env, String, Vec};

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Strategy {
    pub address: Address,
    pub name: String,
    pub paused: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetStrategySet {
    pub address: Address,
    pub strategies: Vec<Strategy>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StrategyAllocation {
    pub strategy_address: Address,
    pub amount: i128,
    pub paused: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CurrentAssetInvestmentAllocation {
    pub asset: Address,
    pub total_amount: i128,
    pub idle_amount: i128,
    pub invested_amount: i128,
    pub strategy_allocations: Vec<StrategyAllocation>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetInvestmentAllocation {
    pub asset: Address,
    pub strategy_allocations: Vec<Option<StrategyAllocation>>,
}

/// DeFindex rebalance instructions (`vault/src/models.rs`).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Instruction {
    /// (strategy, amount)
    Unwind(Address, i128),
    /// (strategy, amount)
    Invest(Address, i128),
    /// (token in, token out, amount in, minimum out, deadline)
    SwapExactIn(Address, Address, i128, i128, u64),
    /// (token in, token out, amount out, maximum in, deadline)
    SwapExactOut(Address, Address, i128, i128, u64),
}

/// Return value of `deposit`: amounts taken, shares minted, allocations if `invest`.
pub type RetourDepot = (
    Vec<i128>,
    i128,
    Option<Vec<Option<AssetInvestmentAllocation>>>,
);

#[contractclient(name = "DefindexVaultClient")]
pub trait DefindexVault {
    fn deposit(
        env: Env,
        amounts_desired: Vec<i128>,
        amounts_min: Vec<i128>,
        from: Address,
        invest: bool,
    ) -> RetourDepot;
    fn get_assets(env: Env) -> Vec<AssetStrategySet>;
    /// Public view: calls `fetch_total_managed_funds(e, false)`, without locking fees.
    fn fetch_total_managed_funds(env: Env) -> Vec<CurrentAssetInvestmentAllocation>;
    fn total_supply(env: Env) -> i128;
    fn rebalance(env: Env, caller: Address, instructions: Vec<Instruction>);
}
