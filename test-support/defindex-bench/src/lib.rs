//! The real DeFindex vault in the Soroban test bench (`banc`): pre-audit invariants, 22 November 2026.
//!
//! Choice: the DeFindex source is not embedded (it uses soroban-sdk 22, a second host stack to compile,
//! and a contract DLL on Windows is limited to 65,535 exports). Instead the tests use the **binary deployed**
//! on testnet, read only over RPC (`scripts/fetch-defindex-wasm.mjs`), sha256
//! `f345228d…16be` = `hashes.defindex_vault` of defindex-io/stellar-contracts (commit 529f7c50) =
//! the wasm of demo vaults A, B and C deployed on 21 November 2026. The bench runs it in its VM
//! (`env.register(wasm, args)`). Benefit: the tests exercise what runs on chain, not a rewrite.
//! Licence of the binary: GPL-3.0. It is fetched at test time and is not stored in this repository.
//!
//! This crate provides: a loader for the wasm bytes and their hash, a full client of the vault, its error
//! codes, and `creer_vault` (create vault). The DeFindex invariant tests live in `tests/`. The
//! `combo-router` and `rebalance-guard` crates also use it for their tests against the real vault.
#![no_std]

use interfaces::defindex::{
    AssetStrategySet, CurrentAssetInvestmentAllocation, Instruction, RetourDepot,
};
use soroban_sdk::{contractclient, contracterror, Address, Env, Map, String, Val, Vec};

/// Wasm of the DeFindex vault deployed by the testnet factory (`CDSCWE4G…4A32`).
///
/// The binary is GPL-3.0 and is not part of this repository. It is read at test time from
/// `wasm/defindex_vault_f345228d.wasm` in this crate (ignored by git), or from the path in the
/// `DEFINDEX_VAULT_WASM` environment variable. `node scripts/fetch-defindex-wasm.mjs` downloads it
/// from the Stellar testnet (read only) and checks its sha256. The test
/// `le_wasm_est_celui_du_testnet` checks the sha256 again before any other test relies on it.
pub fn wasm_vault() -> &'static [u8] {
    extern crate std;
    static WASM: std::sync::OnceLock<std::vec::Vec<u8>> = std::sync::OnceLock::new();
    WASM.get_or_init(|| {
        let path = match std::env::var("DEFINDEX_VAULT_WASM") {
            Ok(p) => std::path::PathBuf::from(p),
            Err(_) => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("wasm/defindex_vault_f345228d.wasm"),
        };
        std::fs::read(&path).unwrap_or_else(|e| {
            panic!(
                "DeFindex vault wasm not found at {} ({e}). Run `node scripts/fetch-defindex-wasm.mjs` from the repository root first.",
                path.display()
            )
        })
    })
}
/// Expected sha256 of `wasm_vault()` (checked by the test `le_wasm_est_celui_du_testnet`).
pub const SHA256_VAULT: [u8; 32] = [
    0xf3, 0x45, 0x22, 0x8d, 0xca, 0x59, 0xc6, 0x60, 0x57, 0x89, 0x62, 0x0e, 0x9e, 0xc6, 0x2f, 0xf4,
    0x84, 0x7a, 0x09, 0x27, 0xc3, 0x3d, 0xac, 0x75, 0x81, 0xa9, 0x55, 0xfe, 0x74, 0x60, 0x16, 0xbe,
];
/// Shares locked forever on the first deposit (`vault/src/lib.rs`, `MINIMUM_LIQUIDITY`).
pub const MINIMUM_LIQUIDITY: i128 = 1_000;
/// DeFindex protocol fee rate read on our vaults on 25 October 2026 (`get_fees` = [0, 2000]).
pub const TAUX_PROTOCOLE_BPS: u32 = 2_000;

/// Vault error codes (`vault/src/error.rs`, commit 529f7c50). All codes of the public ABI are
/// mirrored so that `try_` calls can decode them.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ErreurVault {
    NotInitialized = 100,
    InvalidRatio = 101,
    StrategyDoesNotSupportAsset = 102,
    NoAssetAllocation = 103,
    RolesIncomplete = 104,
    MetadataIncomplete = 105,
    MaximumFeeExceeded = 106,
    DuplicatedAsset = 107,
    DuplicatedStrategy = 108,
    AmountNotAllowed = 110,
    InsufficientBalance = 111,
    WrongAmountsLength = 112,
    WrongLockedFees = 113,
    InsufficientManagedFunds = 114,
    MissingInstructionData = 115,
    UnsupportedAsset = 116,
    InsufficientAmount = 117,
    NoOptimalAmounts = 118,
    WrongInvestmentLength = 119,
    ArithmeticError = 120,
    Overflow = 121,
    WrongAssetAddress = 122,
    WrongStrategiesLength = 123,
    AmountOverTotalSupply = 124,
    NoInstructions = 125,
    NotUpgradable = 126,
    Underflow = 127,
    UnwindMoreThanAvailable = 128,
    InsufficientFeesToRelease = 129,
    Unauthorized = 130,
    RoleNotFound = 131,
    ManagerNotInQueue = 132,
    SetManagerBeforeTime = 133,
    QueueEmpty = 134,
    StrategyNotFound = 140,
    StrategyPausedOrNotFound = 141,
    StrategyWithdrawError = 142,
    StrategyInvestError = 143,
    StrategyPaused = 144,
    AssetNotFound = 150,
    NoAssetsProvided = 151,
    InsufficientOutputAmount = 160,
    ExcessiveInputAmount = 161,
    InvalidFeeBps = 162,
    LibrarySortIdenticalTokens = 190,
    SoroswapRouterError = 200,
    SwapExactInError = 201,
    SwapExactOutError = 202,
}

/// Client of the real vault: the public functions the invariants need (`vault/src/interface.rs`).
#[contractclient(name = "VaultReelClient")]
pub trait VaultReel {
    fn deposit(
        env: Env,
        amounts_desired: Vec<i128>,
        amounts_min: Vec<i128>,
        from: Address,
        invest: bool,
    ) -> Result<RetourDepot, ErreurVault>;
    fn withdraw(
        env: Env,
        withdraw_shares: i128,
        min_amounts_out: Vec<i128>,
        from: Address,
    ) -> Result<Vec<i128>, ErreurVault>;
    fn rescue(env: Env, strategy_address: Address, caller: Address) -> Result<(), ErreurVault>;
    fn pause_strategy(
        env: Env,
        strategy_address: Address,
        caller: Address,
    ) -> Result<(), ErreurVault>;
    fn unpause_strategy(
        env: Env,
        strategy_address: Address,
        caller: Address,
    ) -> Result<(), ErreurVault>;
    fn rebalance(
        env: Env,
        caller: Address,
        instructions: Vec<Instruction>,
    ) -> Result<(), ErreurVault>;
    fn get_assets(env: Env) -> Result<Vec<AssetStrategySet>, ErreurVault>;
    fn fetch_total_managed_funds(
        env: Env,
    ) -> Result<Vec<CurrentAssetInvestmentAllocation>, ErreurVault>;
    fn get_asset_amounts_per_shares(env: Env, vault_shares: i128)
        -> Result<Vec<i128>, ErreurVault>;
    fn get_fees(env: Env) -> (u32, u32);
    /// Locks fees on strategy gains (manager). The return value (`Vec<Report>`) is not decoded.
    fn lock_fees(env: Env, new_fee_bps: Option<u32>) -> Result<Val, ErreurVault>;
    /// Updates the strategy reports (gains) without locking. Public, no authorisation.
    fn report(env: Env) -> Result<Val, ErreurVault>;
    fn set_manager(env: Env, new_manager: Address) -> Result<(), ErreurVault>;
    fn get_manager(env: Env) -> Result<Address, ErreurVault>;
    fn set_emergency_manager(env: Env, emergency_manager: Address);
    fn set_rebalance_manager(env: Env, new_rebalance_manager: Address);
    fn get_rebalance_manager(env: Env) -> Result<Address, ErreurVault>;
    // SEP-41 share token (`vault/src/token/contract.rs`).
    fn total_supply(env: Env) -> i128;
    fn balance(env: Env, id: Address) -> i128;
    fn transfer(env: Env, from: Address, to: Address, amount: i128);
    fn decimals(env: Env) -> u32;
}

/// The four vault roles (factory keys: 0 emergency, 1 fees, 2 manager, 3 rebalance).
#[derive(Clone)]
pub struct Roles {
    pub urgence: Address,
    pub frais: Address,
    pub manager: Address,
    pub rebalance: Address,
}

/// Registers the real DeFindex vault with the OLTA vault settings (`upgradable = false`) and a
/// vault fee rate `vault_fee` (0 at OLTA). `routeur`: Soroswap router (a mock in tests).
pub fn creer_vault(
    env: &Env,
    actifs: Vec<AssetStrategySet>,
    roles: &Roles,
    routeur: &Address,
    vault_fee: u32,
    recepteur_protocole: &Address,
) -> Address {
    let mut r: Map<u32, Address> = Map::new(env);
    r.set(0, roles.urgence.clone());
    r.set(1, roles.frais.clone());
    r.set(2, roles.manager.clone());
    r.set(3, roles.rebalance.clone());
    let mut ns: Map<String, String> = Map::new(env);
    ns.set(
        String::from_str(env, "name"),
        String::from_str(env, "Invariants"),
    );
    ns.set(
        String::from_str(env, "symbol"),
        String::from_str(env, "INV"),
    );
    env.register(
        wasm_vault(),
        (
            actifs,
            r,
            vault_fee,
            recepteur_protocole.clone(),
            TAUX_PROTOCOLE_BPS,
            routeur.clone(),
            ns,
            false,
        ),
    )
}

/// Asset with no strategy (the case of the stage 1 OLTA vaults).
pub fn actif_seul(env: &Env, jeton: &Address) -> AssetStrategySet {
    AssetStrategySet {
        address: jeton.clone(),
        strategies: Vec::new(env),
    }
}
