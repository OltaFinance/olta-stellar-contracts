//! DeFindex vault mock. Mirrors the public ABI of defindex-io/stellar-contracts,
//! commit 529f7c50, `vault/src`.
//!
//! An independent rewrite of the behaviour read in that source (no DeFindex code is copied):
//! - `deposit`: `from.require_auth()`, optimal amounts as in `utils.rs`
//!   (`calculate_deposit_amounts_and_shares_to_mint`, rounded up for the assets that are not fixed),
//!   `from → vault` transfers called by the vault, 1,000 shares locked on the first deposit;
//! - `rebalance`: RebalanceManager or Manager role, then `caller.require_auth()` (`access.rs`),
//!   direct-pair swaps with authorisation of the transfer to the pair (`router.rs`);
//! - the SEP-41 share token (`balance`, `transfer`, `total_supply`).
//!
//! No strategy: everything is "idle", like the OLTA testnet vaults.
//!
//! Test modes: `deviation` (the vault pulls 1 unit too many on the first asset),
//! `reentree` (re-entry: the vault calls back a given contract during the deposit).
use crate::routeur::MaquetteRouteurClient;
use soroban_sdk::{
    auth::{ContractContext, InvokerContractAuthEntry, SubContractInvocation},
    contract, contracterror, contractimpl, contracttype,
    token::TokenClient,
    vec, Address, Env, IntoVal, String, Symbol, Val, Vec,
};

pub const MINIMUM_LIQUIDITY: i128 = 1000;

/// Return value of `deposit`: amounts taken, shares minted, allocations.
pub type RetourDepot = (
    Vec<i128>,
    i128,
    Option<Vec<Option<AssetInvestmentAllocation>>>,
);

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

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Instruction {
    Unwind(Address, i128),
    Invest(Address, i128),
    SwapExactIn(Address, Address, i128, i128, u64),
    SwapExactOut(Address, Address, i128, i128, u64),
}

/// Error codes matching DeFindex `vault/src/error.rs` (public ABI).
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ErreurVault {
    AmountNotAllowed = 110,
    WrongAmountsLength = 112,
    UnsupportedAsset = 116,
    InsufficientAmount = 117,
    NoOptimalAmounts = 118,
    ArithmeticError = 120,
    NoInstructions = 125,
    Unauthorized = 130,
    StrategyNotFound = 140,
    ExcessiveInputAmount = 161,
    SwapExactInError = 201,
    SwapExactOutError = 202,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Actifs,
    Routeur,
    Manager,
    RebalanceManager,
    TotalParts,
    Solde(Address),
    Deviation,
    Reentree,
}

#[contract]
pub struct MaquetteVault;

#[contractimpl]
impl MaquetteVault {
    pub fn __constructor(
        env: Env,
        actifs: Vec<Address>,
        routeur: Address,
        manager: Address,
        rebalance_manager: Address,
    ) {
        let s = env.storage().instance();
        s.set(&Cle::Actifs, &actifs);
        s.set(&Cle::Routeur, &routeur);
        s.set(&Cle::Manager, &manager);
        s.set(&Cle::RebalanceManager, &rebalance_manager);
        s.set(&Cle::TotalParts, &0i128);
    }

    // ----- Test settings -----

    pub fn regler_deviation(env: Env, deviation: bool) {
        env.storage().instance().set(&Cle::Deviation, &deviation);
    }

    pub fn regler_reentree(env: Env, cible: Option<Address>) {
        env.storage().instance().set(&Cle::Reentree, &cible);
    }

    // ----- Roles (as in `access.rs`) -----

    pub fn set_rebalance_manager(env: Env, nouveau: Address) {
        let manager: Address = env.storage().instance().get(&Cle::Manager).unwrap();
        manager.require_auth();
        env.storage()
            .instance()
            .set(&Cle::RebalanceManager, &nouveau);
    }

    pub fn get_rebalance_manager(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&Cle::RebalanceManager)
            .unwrap()
    }

    // ----- Views -----

    pub fn get_assets(env: Env) -> Vec<AssetStrategySet> {
        let mut r = Vec::new(&env);
        for a in Self::actifs(&env).iter() {
            r.push_back(AssetStrategySet {
                address: a,
                strategies: Vec::new(&env),
            });
        }
        r
    }

    pub fn fetch_total_managed_funds(env: Env) -> Vec<CurrentAssetInvestmentAllocation> {
        let moi = env.current_contract_address();
        let mut r = Vec::new(&env);
        for a in Self::actifs(&env).iter() {
            let total = TokenClient::new(&env, &a).balance(&moi);
            r.push_back(CurrentAssetInvestmentAllocation {
                asset: a,
                total_amount: total,
                idle_amount: total,
                invested_amount: 0,
                strategy_allocations: Vec::new(&env),
            });
        }
        r
    }

    // ----- Share token (SEP-41, subset) -----

    pub fn total_supply(env: Env) -> i128 {
        env.storage().instance().get(&Cle::TotalParts).unwrap_or(0)
    }

    pub fn balance(env: Env, id: Address) -> i128 {
        env.storage().persistent().get(&Cle::Solde(id)).unwrap_or(0)
    }

    pub fn decimals(_env: Env) -> u32 {
        7
    }

    pub fn transfer(env: Env, from: Address, to: Address, amount: i128) {
        from.require_auth();
        if amount < 0 {
            panic!("montant négatif");
        }
        let a = Self::balance(env.clone(), from.clone());
        if a < amount {
            panic!("solde de parts insuffisant");
        }
        env.storage()
            .persistent()
            .set(&Cle::Solde(from), &(a - amount));
        let b = Self::balance(env.clone(), to.clone());
        env.storage()
            .persistent()
            .set(&Cle::Solde(to), &(b + amount));
    }

    // ----- Deposit (as in `lib.rs::deposit` and `deposit.rs::process_deposit`) -----

    pub fn deposit(
        env: Env,
        amounts_desired: Vec<i128>,
        amounts_min: Vec<i128>,
        from: Address,
        _invest: bool,
    ) -> Result<RetourDepot, ErreurVault> {
        from.require_auth();
        let fonds = Self::fetch_total_managed_funds(env.clone());
        let n = fonds.len();
        if n != amounts_desired.len() || n != amounts_min.len() {
            return Err(ErreurVault::WrongAmountsLength);
        }
        for a in amounts_desired.iter() {
            if a < 0 {
                return Err(ErreurVault::AmountNotAllowed);
            }
        }
        let total_parts = Self::total_supply(env.clone());
        let (montants, parts) = if n == 1 {
            let d = amounts_desired.get(0).unwrap();
            let p = if total_parts == 0 {
                d
            } else {
                let f = fonds.get(0).unwrap().total_amount;
                if f == 0 {
                    return Err(ErreurVault::ArithmeticError);
                }
                total_parts * d / f
            };
            (amounts_desired.clone(), p)
        } else if total_parts == 0 {
            let mut somme = 0i128;
            for a in amounts_desired.iter() {
                somme += a;
            }
            (amounts_desired.clone(), somme)
        } else {
            Self::optimaux(&env, &fonds, &amounts_desired, &amounts_min, total_parts)?
        };

        let moi = env.current_contract_address();
        let deviation: bool = env
            .storage()
            .instance()
            .get(&Cle::Deviation)
            .unwrap_or(false);
        for i in 0..n {
            let m = montants.get(i).unwrap();
            if m < amounts_min.get(i).unwrap() {
                return Err(ErreurVault::NoOptimalAmounts);
            }
            if m > 0 {
                let tire = if deviation && i == 0 { m + 1 } else { m };
                TokenClient::new(&env, &fonds.get(i).unwrap().asset).transfer(&from, &moi, &tire);
            }
        }

        let reentree: Option<Address> =
            env.storage().instance().get(&Cle::Reentree).unwrap_or(None);
        if let Some(cible) = reentree {
            // Tries to call back the calling contract during the deposit.
            let _: Val = env.invoke_contract(&cible, &Symbol::new(&env, "en_pause"), vec![&env]);
        }

        if parts <= 0 {
            return Err(ErreurVault::InsufficientAmount);
        }
        if total_parts == 0 {
            if parts <= MINIMUM_LIQUIDITY {
                return Err(ErreurVault::InsufficientAmount);
            }
            Self::emettre(&env, &moi, MINIMUM_LIQUIDITY);
            Self::emettre(&env, &from, parts - MINIMUM_LIQUIDITY);
        } else {
            Self::emettre(&env, &from, parts);
        }
        Ok((montants, parts, None))
    }

    // ----- Rebalance (as in `lib.rs::rebalance` and `router.rs`) -----

    pub fn rebalance(
        env: Env,
        caller: Address,
        instructions: Vec<Instruction>,
    ) -> Result<(), ErreurVault> {
        let s = env.storage().instance();
        let rm: Address = s.get(&Cle::RebalanceManager).unwrap();
        let m: Address = s.get(&Cle::Manager).unwrap();
        if caller != rm && caller != m {
            return Err(ErreurVault::Unauthorized);
        }
        caller.require_auth();
        if instructions.is_empty() {
            return Err(ErreurVault::NoInstructions);
        }
        let routeur_adr: Address = s.get(&Cle::Routeur).unwrap();
        let routeur = MaquetteRouteurClient::new(&env, &routeur_adr);
        let moi = env.current_contract_address();
        for ins in instructions.iter() {
            match ins {
                Instruction::Unwind(_, _) | Instruction::Invest(_, _) => {
                    return Err(ErreurVault::StrategyNotFound);
                }
                Instruction::SwapExactIn(a, b, entree, min, echeance) => {
                    Self::exiger_actifs(&env, &a, &b)?;
                    let paire = routeur.router_pair_for(&a, &b);
                    Self::autoriser_transfert(&env, &a, &moi, &paire, entree);
                    let chemin = vec![&env, a, b];
                    if !matches!(
                        routeur.try_swap_exact_tokens_for_tokens(
                            &entree, &min, &chemin, &moi, &echeance
                        ),
                        Ok(Ok(_))
                    ) {
                        return Err(ErreurVault::SwapExactInError);
                    }
                }
                Instruction::SwapExactOut(a, b, sortie, entree_max, echeance) => {
                    Self::exiger_actifs(&env, &a, &b)?;
                    let paire = routeur.router_pair_for(&a, &b);
                    let chemin = vec![&env, a.clone(), b];
                    let entree = routeur
                        .router_get_amounts_in(&sortie, &chemin)
                        .get(0)
                        .unwrap();
                    if entree > entree_max {
                        return Err(ErreurVault::ExcessiveInputAmount);
                    }
                    Self::autoriser_transfert(&env, &a, &moi, &paire, entree);
                    if !matches!(
                        routeur.try_swap_tokens_for_exact_tokens(
                            &sortie,
                            &entree_max,
                            &chemin,
                            &moi,
                            &echeance
                        ),
                        Ok(Ok(_))
                    ) {
                        return Err(ErreurVault::SwapExactOutError);
                    }
                }
            }
        }
        Ok(())
    }
}

impl MaquetteVault {
    fn actifs(env: &Env) -> Vec<Address> {
        env.storage().instance().get(&Cle::Actifs).unwrap()
    }

    fn emettre(env: &Env, a: &Address, montant: i128) {
        let s = Self::balance(env.clone(), a.clone());
        env.storage()
            .persistent()
            .set(&Cle::Solde(a.clone()), &(s + montant));
        let t = Self::total_supply(env.clone());
        env.storage()
            .instance()
            .set(&Cle::TotalParts, &(t + montant));
    }

    fn exiger_actifs(env: &Env, a: &Address, b: &Address) -> Result<(), ErreurVault> {
        let actifs = Self::actifs(env);
        if actifs.contains(a) && actifs.contains(b) {
            Ok(())
        } else {
            Err(ErreurVault::UnsupportedAsset)
        }
    }

    fn autoriser_transfert(
        env: &Env,
        jeton: &Address,
        de: &Address,
        vers: &Address,
        montant: i128,
    ) {
        env.authorize_as_current_contract(vec![
            env,
            InvokerContractAuthEntry::Contract(SubContractInvocation {
                context: ContractContext {
                    contract: jeton.clone(),
                    fn_name: Symbol::new(env, "transfer"),
                    args: (de.clone(), vers.clone(), montant).into_val(env),
                },
                sub_invocations: vec![env],
            }),
        ]);
    }

    /// DeFindex optimal amounts: the first fixed asset (in asset order, with a non-zero reserve)
    /// for which all the other optimal amounts fit within the desired amounts.
    fn optimaux(
        env: &Env,
        fonds: &Vec<CurrentAssetInvestmentAllocation>,
        voulus: &Vec<i128>,
        mins: &Vec<i128>,
        total_parts: i128,
    ) -> Result<(Vec<i128>, i128), ErreurVault> {
        let n = fonds.len();
        for i in 0..n {
            let ri = fonds.get(i).unwrap().total_amount;
            if ri == 0 {
                continue;
            }
            let vi = voulus.get(i).unwrap();
            if vi == 0 {
                // DeFindex: panic_with_error InsufficientAmount in this case.
                return Err(ErreurVault::InsufficientAmount);
            }
            let mut opt = Vec::new(env);
            for j in 0..n {
                if j == i {
                    opt.push_back(vi);
                } else {
                    let rj = fonds.get(j).unwrap().total_amount;
                    let p = rj * vi;
                    let q = p / ri;
                    opt.push_back(if p % ri != 0 { q + 1 } else { q });
                }
            }
            let parts = total_parts * vi / ri;
            let mut sauter = false;
            for j in 0..n {
                if j == i || fonds.get(j).unwrap().total_amount == 0 {
                    continue;
                }
                let o = opt.get(j).unwrap();
                if o > voulus.get(j).unwrap() || o < mins.get(j).unwrap() {
                    sauter = true;
                    break;
                }
            }
            if !sauter {
                return Ok((opt, parts));
            }
        }
        Err(ErreurVault::NoOptimalAmounts)
    }
}
