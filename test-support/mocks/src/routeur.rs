//! Soroswap router mock: an independent rewrite of the behaviour read in
//! `contracts/router/src/lib.rs`, commit 6eade008.
//!
//! Reproduces what matters for our contracts:
//! - negative amounts refused (402), `to.require_auth()`, deadline `ts >= deadline` refused (403);
//! - minimum output (407), maximum input (408);
//! - the input token goes from `to` to the pair through a transfer called by the router
//!   (so it must be pre-authorised if `to` is a contract); the output comes from the pair.
//!
//! Price: fixed rate per (input, output) pair, `output = input × num / den`, rounded down.
//! "Cheat" mode (`triche`): the router reports the full output but pays only half of it.
use crate::paire::MaquettePaireClient;
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, token::TokenClient, Address, Env, Vec,
};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ErreurRouteur {
    NegativeNotAllowed = 402,
    DeadlineExpired = 403,
    InsufficientOutputAmount = 407,
    ExcessiveInputAmount = 408,
    PairDoesNotExist = 409,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Paire,
    Taux(Address, Address),
    Triche,
}

#[contract]
pub struct MaquetteRouteur;

#[contractimpl]
impl MaquetteRouteur {
    pub fn __constructor(env: Env, paire: Address) {
        env.storage().instance().set(&Cle::Paire, &paire);
    }

    pub fn regler_taux(env: Env, entree: Address, sortie: Address, num: i128, den: i128) {
        env.storage()
            .instance()
            .set(&Cle::Taux(entree, sortie), &(num, den));
    }

    pub fn regler_triche(env: Env, triche: bool) {
        env.storage().instance().set(&Cle::Triche, &triche);
    }

    pub fn router_pair_for(env: Env, _token_a: Address, _token_b: Address) -> Address {
        env.storage().instance().get(&Cle::Paire).unwrap()
    }

    pub fn router_get_amounts_out(
        env: Env,
        amount_in: i128,
        path: Vec<Address>,
    ) -> Result<Vec<i128>, ErreurRouteur> {
        let mut montants = Vec::new(&env);
        let mut m = amount_in;
        montants.push_back(m);
        for i in 0..path.len() - 1 {
            let (num, den) = Self::taux(&env, &path.get(i).unwrap(), &path.get(i + 1).unwrap())?;
            m = m * num / den;
            montants.push_back(m);
        }
        Ok(montants)
    }

    pub fn router_get_amounts_in(
        env: Env,
        amount_out: i128,
        path: Vec<Address>,
    ) -> Result<Vec<i128>, ErreurRouteur> {
        let n = path.len();
        let mut inverse = Vec::new(&env);
        let mut m = amount_out;
        inverse.push_back(m);
        for i in (1..n).rev() {
            let (num, den) = Self::taux(&env, &path.get(i - 1).unwrap(), &path.get(i).unwrap())?;
            // input = ceil(output × den / num)
            m = (m * den + num - 1) / num;
            inverse.push_back(m);
        }
        let mut montants = Vec::new(&env);
        for i in (0..inverse.len()).rev() {
            montants.push_back(inverse.get(i).unwrap());
        }
        Ok(montants)
    }

    pub fn swap_exact_tokens_for_tokens(
        env: Env,
        amount_in: i128,
        amount_out_min: i128,
        path: Vec<Address>,
        to: Address,
        deadline: u64,
    ) -> Result<Vec<i128>, ErreurRouteur> {
        if amount_in < 0 || amount_out_min < 0 {
            return Err(ErreurRouteur::NegativeNotAllowed);
        }
        to.require_auth();
        Self::echeance(&env, deadline)?;
        let montants = Self::router_get_amounts_out(env.clone(), amount_in, path.clone())?;
        let sortie = montants.get(montants.len() - 1).unwrap();
        if sortie < amount_out_min {
            return Err(ErreurRouteur::InsufficientOutputAmount);
        }
        Self::executer(&env, &path, &to, amount_in, sortie);
        Ok(montants)
    }

    pub fn swap_tokens_for_exact_tokens(
        env: Env,
        amount_out: i128,
        amount_in_max: i128,
        path: Vec<Address>,
        to: Address,
        deadline: u64,
    ) -> Result<Vec<i128>, ErreurRouteur> {
        if amount_out < 0 || amount_in_max < 0 {
            return Err(ErreurRouteur::NegativeNotAllowed);
        }
        to.require_auth();
        Self::echeance(&env, deadline)?;
        let montants = Self::router_get_amounts_in(env.clone(), amount_out, path.clone())?;
        let entree = montants.get(0).unwrap();
        if entree > amount_in_max {
            return Err(ErreurRouteur::ExcessiveInputAmount);
        }
        Self::executer(&env, &path, &to, entree, amount_out);
        Ok(montants)
    }
}

impl MaquetteRouteur {
    fn taux(env: &Env, a: &Address, b: &Address) -> Result<(i128, i128), ErreurRouteur> {
        env.storage()
            .instance()
            .get(&Cle::Taux(a.clone(), b.clone()))
            .ok_or(ErreurRouteur::PairDoesNotExist)
    }

    fn echeance(env: &Env, deadline: u64) -> Result<(), ErreurRouteur> {
        if env.ledger().timestamp() >= deadline {
            Err(ErreurRouteur::DeadlineExpired)
        } else {
            Ok(())
        }
    }

    fn executer(env: &Env, path: &Vec<Address>, to: &Address, entree: i128, sortie: i128) {
        let paire: Address = env.storage().instance().get(&Cle::Paire).unwrap();
        // As in Soroswap: the input is transferred from `to`, called by the router.
        TokenClient::new(env, &path.get(0).unwrap()).transfer(to, &paire, &entree);
        let triche: bool = env.storage().instance().get(&Cle::Triche).unwrap_or(false);
        let verse = if triche { sortie / 2 } else { sortie };
        MaquettePaireClient::new(env, &paire).envoyer(
            &path.get(path.len() - 1).unwrap(),
            to,
            &verse,
        );
    }
}
