//! Shared bench for the DeFindex invariants: real vault wasm (testnet, f345228d), SAC tokens of the bench,
//! strategy mock and Soroswap router mock (the router is used only for rebalance).
#![allow(dead_code)]
extern crate std;

use defindex_bench::{actif_seul, creer_vault, ErreurVault, Roles, VaultReelClient};
use interfaces::defindex::{AssetStrategySet, Strategy};
use mocks::paire::MaquettePaire;
use mocks::routeur::{MaquetteRouteur, MaquetteRouteurClient};
use mocks::strategie::{MaquetteStrategie, MaquetteStrategieClient};
use proptest::test_runner::Config;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{StellarAssetClient, TokenClient},
    vec, Address, Env, String, Vec,
};

pub const T0: u64 = 1_800_000_000;
/// One unit of a 7-decimal token.
pub const U: i128 = 10_000_000;

/// Number of cases: `PROPTEST_CASES` if set, otherwise `defaut`. No regression file is written.
pub fn config(defaut: u32) -> Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(defaut);
    Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    }
}

pub struct Banc<'a> {
    pub env: Env,
    pub jetons: std::vec::Vec<Address>,
    pub vault: VaultReelClient<'a>,
    pub roles: Roles,
    pub routeur: MaquetteRouteurClient<'a>,
    pub paire: Address,
    pub strategie: Option<MaquetteStrategieClient<'a>>,
}

pub fn jeton(env: &Env) -> Address {
    env.register_stellar_asset_contract_v2(Address::generate(env))
        .address()
}

pub fn frapper(env: &Env, j: &Address, a: &Address, m: i128) {
    StellarAssetClient::new(env, j).mint(a, &m);
}

pub fn solde(env: &Env, j: &Address, a: &Address) -> i128 {
    TokenClient::new(env, j).balance(a)
}

/// Real vault with `n` assets (SAC). `avec_strategie` (with strategy): a strategy mock on the first asset.
/// `vault_fee`: 0 at OLTA. All signatures are mocked (`mock_all_auths`) unless stated otherwise.
pub fn banc<'a>(n: usize, avec_strategie: bool, vault_fee: u32) -> Banc<'a> {
    let env = Env::default();
    env.ledger().set_timestamp(T0);
    env.mock_all_auths();
    let jetons: std::vec::Vec<Address> = (0..n).map(|_| jeton(&env)).collect();
    let paire = env.register(MaquettePaire, ());
    let routeur =
        MaquetteRouteurClient::new(&env, &env.register(MaquetteRouteur, (paire.clone(),)));
    let roles = Roles {
        urgence: Address::generate(&env),
        frais: Address::generate(&env),
        manager: Address::generate(&env),
        rebalance: Address::generate(&env),
    };
    let mut actifs: Vec<AssetStrategySet> = Vec::new(&env);
    let mut strategie = None;
    for (i, j) in jetons.iter().enumerate() {
        if i == 0 && avec_strategie {
            let s = env.register(
                MaquetteStrategie,
                (j.clone(), Vec::<soroban_sdk::Val>::new(&env)),
            );
            actifs.push_back(AssetStrategySet {
                address: j.clone(),
                strategies: vec![
                    &env,
                    Strategy {
                        address: s.clone(),
                        name: String::from_str(&env, "maquette"),
                        paused: false,
                    },
                ],
            });
            strategie = Some(MaquetteStrategieClient::new(&env, &s));
        } else {
            actifs.push_back(actif_seul(&env, j));
        }
    }
    let protocole = Address::generate(&env);
    let vault = VaultReelClient::new(
        &env,
        &creer_vault(
            &env,
            actifs,
            &roles,
            &routeur.address,
            vault_fee,
            &protocole,
        ),
    );
    env.cost_estimate().budget().reset_unlimited();
    Banc {
        env,
        jetons,
        vault,
        roles,
        routeur,
        paire,
        strategie,
    }
}

/// Managed totals per asset (public view, no fee locking).
pub fn totaux(b: &Banc) -> std::vec::Vec<i128> {
    b.vault
        .fetch_total_managed_funds()
        .iter()
        .map(|f| f.total_amount)
        .collect()
}

pub fn v(env: &Env, xs: &[i128]) -> Vec<i128> {
    let mut r = Vec::new(env);
    for x in xs {
        r.push_back(*x);
    }
    r
}

/// Vault error code, or `None` if the call succeeded or failed outside the contract (signature, host).
pub fn code<T, C>(r: &Result<T, Result<ErreurVault, C>>) -> Option<ErreurVault> {
    match r {
        Err(Ok(e)) => Some(*e),
        _ => None,
    }
}

/// True if the call failed on the host side (missing or wrong signature), not with a vault code.
pub fn refus_hote<T, C>(r: &Result<T, Result<ErreurVault, C>>) -> bool {
    matches!(r, Err(Err(_)))
}
