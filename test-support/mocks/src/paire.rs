//! Soroswap pair mock: holds the liquidity and pays the output of a swap.
//! No authorisation: test mock only, called by the router mock.
use soroban_sdk::{contract, contractimpl, token::TokenClient, Address, Env};

#[contract]
pub struct MaquettePaire;

#[contractimpl]
impl MaquettePaire {
    pub fn envoyer(env: Env, jeton: Address, a: Address, montant: i128) {
        TokenClient::new(&env, &jeton).transfer(&env.current_contract_address(), &a, &montant);
    }
}
