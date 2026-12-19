//! OLTA combo router: in a single invocation, the user pays with one token (USDC by default),
//! the contract swaps that payment on Soroswap into the assets of each selected DeFindex vault,
//! deposits into each vault and hands the shares to the user. All or nothing: any failing
//! guard reverts the whole transaction. No OLTA fee.
//!
//! Authorization design (taken from the DeFindex and Soroswap code, see `interfaces`):
//! - The user signs a single thing: `combo(...)` with all its arguments, and under it the
//!   transfer `jeton.transfer(utilisateur, combo, montant_total)`. These arguments are known at
//!   signing time, so the signature does not depend on prices at execution time.
//! - The combo is the depositor (`from = combo`) and then transfers the shares. Reason: `deposit` pulls
//!   the tokens with `transfer(from, vault, montant)` using amounts the vault computes at
//!   execution. With `from = utilisateur` (user), the user would have to sign those exact amounts
//!   before knowing the swap outputs, and the signature would break on any price move.
//!   With `from = combo`, the combo authorizes these transfers itself (`authorize_as_current_contract`)
//!   after computing the exact amounts the same way DeFindex computes them.
//! - Swaps use `to = combo`. The combo authorizes the transfer to the pair, as
//!   DeFindex does in `vault/src/router.rs`.
//!
//! The combo keeps nothing: leftovers go back to the user (or to the vault under a signed threshold,
//! see below) and a final invariant checks that every touched balance is back to its starting value.
//!
//! Fixes from the review of 21 November 2026:
//! - Leftovers: each `SwapActif` carries `reliquat_max_au_vault` (maximum leftover left to the vault),
//!   signed by the user with the rest. A non-zero leftover at or below this threshold is left to the vault
//!   (to the benefit of its holders). Above it, the leftover is returned to the user as before. Reason: on
//!   mainnet, USDC, EURC and other classic assets refuse a transfer to an account without a trustline, and
//!   the whole combo would fail over a few units. The app must check trustlines before the purchase anyway
//!   (DeFindex in-kind withdrawal requires them too) and set this threshold to dust.
//! - Budget: cap `MAX_JAMBES` (15) on the total legs across all orders (one leg per asset,
//!   plus one per swap hop beyond the first), measured on testnet: memory binds before instructions.
//! - Rent: `combo` no longer extends anything. `prolonger(vaults)` (extend) is public and paid by the caller.
//!
//! Variant kept: `combo_multi`, several payment tokens, same engine.
#![no_std]

use interfaces::defindex::DefindexVaultClient;
use interfaces::soroswap::SoroswapRouterClient;
use soroban_sdk::{
    auth::{ContractContext, InvokerContractAuthEntry, SubContractInvocation},
    contract, contracterror, contractevent, contractimpl, contracttype,
    token::TokenClient,
    vec, Address, Env, IntoVal, Map, Symbol, Vec,
};

#[cfg(test)]
mod test;
#[cfg(test)]
mod test_invariants;

pub const MAX_VAULTS: u32 = 5;
pub const MAX_ACTIFS_PAR_VAULT: u32 = 8;
/// Cap on legs per call. One leg = one asset of one vault. A multi-hop swap
/// counts one more per hop beyond the first. Measured on testnet on 21 November 2026 (deploy/mesure-jambes.js):
/// the binding limit is memory (40 MiB per transaction), not instructions (28% of 400 M at
/// most). With 5 vaults, 17 legs pass and 18 exceed memory (wasm test tokens). 15 keeps a
/// margin of about 15%. On mainnet, SAC tokens cost less. Measure again before raising it.
pub const MAX_JAMBES: u32 = 15;
/// Maximum length of a swap path (3 hops).
pub const MAX_CHEMIN: u32 = 4;
pub const MAX_JETONS_PAIEMENT: u32 = 3;
/// A deadline more than one hour away is rejected: a signed intent must not linger.
pub const HORIZON_ECHEANCE_S: u64 = 3_600;

const JOUR_LEDGERS: u32 = 17_280;
const TTL_SEUIL: u32 = 7 * JOUR_LEDGERS;
const TTL_CIBLE: u32 = 30 * JOUR_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Erreur {
    MontantInvalide = 1,
    OrdresVides = 2,
    TropDeVaults = 3,
    SommeIncoherente = 4,
    EcheanceDepassee = 5,
    EcheanceTropLointaine = 6,
    VaultNonAutorise = 7,
    NombreActifsIncoherent = 8,
    CheminInvalide = 9,
    SortieInsuffisante = 10,
    PartsInsuffisantes = 11,
    EnPause = 12,
    Debordement = 13,
    AucunAdminPropose = 14,
    DepotIncoherent = 15,
    SoldeResiduel = 16,
    DepotImpossible = 17,
    VaultEnDouble = 18,
    SortieMinNulle = 19,
    PaiementsInvalides = 20,
    PartsMinNulles = 21,
    TropDeJambes = 22,
}

/// One swap into one vault asset. `chemin[0]` (path) = payment token, last element = the asset.
/// If the asset is the payment token itself, `chemin` has a single element and no swap happens.
/// `reliquat_max_au_vault` (in asset units, signed by the user): a leftover of this asset
/// at or below this threshold stays in the vault instead of being returned. 0 = always returned.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwapActif {
    pub chemin: Vec<Address>,
    pub montant_entree: i128,
    pub sortie_min: i128,
    pub reliquat_max_au_vault: i128,
}

/// One vault of the combo: `swaps` follows the order of the vault's `get_assets()`, one swap per asset.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrdreVault {
    pub vault: Address,
    pub montant_entree: i128,
    pub swaps: Vec<SwapActif>,
    pub parts_min: i128,
}

/// Multi-token variant: no amount per vault (different tokens cannot be added together).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrdreVaultMulti {
    pub vault: Address,
    pub swaps: Vec<SwapActif>,
    pub parts_min: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Paiement {
    pub jeton: Address,
    pub montant: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResultatVault {
    pub vault: Address,
    pub parts: i128,
    pub deposes: Vec<i128>,
    /// Leftover of each asset (returned or left to the vault).
    pub reliquats: Vec<i128>,
    /// Amount of each leftover left to the vault (0 = returned to the user).
    pub laisses_au_vault: Vec<i128>,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Admin,
    AdminPropose,
    Routeur,
    Pause,
    VaultAutorise(Address),
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComboExecute {
    #[topic]
    pub utilisateur: Address,
    pub paiements: Vec<Paiement>,
    pub resultats: Vec<ResultatVault>,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultAutorisation {
    #[topic]
    pub vault: Address,
    pub autorise: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PauseModifiee {
    pub en_pause: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminChange {
    #[topic]
    pub admin: Address,
}

#[contract]
pub struct ComboRouteur;

#[contractimpl]
impl ComboRouteur {
    /// `routeur`: the Soroswap router, fixed for life (no code upgrade, no router change).
    pub fn __constructor(env: Env, admin: Address, routeur: Address) {
        let s = env.storage().instance();
        s.set(&Cle::Admin, &admin);
        s.set(&Cle::Routeur, &routeur);
        s.set(&Cle::Pause, &false);
    }

    /// Combo with a single payment token (the default path).
    pub fn combo(
        env: Env,
        utilisateur: Address,
        jeton_paiement: Address,
        montant_total: i128,
        ordres: Vec<OrdreVault>,
        echeance: u64,
    ) -> Result<Vec<ResultatVault>, Erreur> {
        utilisateur.require_auth();
        let mut multi = Vec::new(&env);
        for o in ordres.iter() {
            if o.montant_entree <= 0 {
                return Err(Erreur::MontantInvalide);
            }
            if somme_swaps(&o.swaps)? != o.montant_entree {
                return Err(Erreur::SommeIncoherente);
            }
            multi.push_back(OrdreVaultMulti {
                vault: o.vault,
                swaps: o.swaps,
                parts_min: o.parts_min,
            });
        }
        let paiements = vec![
            &env,
            Paiement {
                jeton: jeton_paiement,
                montant: montant_total,
            },
        ];
        executer(&env, &utilisateur, &paiements, &multi, echeance)
    }

    /// Variant with several payment tokens. Each swap starts from one of them.
    pub fn combo_multi(
        env: Env,
        utilisateur: Address,
        paiements: Vec<Paiement>,
        ordres: Vec<OrdreVaultMulti>,
        echeance: u64,
    ) -> Result<Vec<ResultatVault>, Erreur> {
        utilisateur.require_auth();
        executer(&env, &utilisateur, &paiements, &ordres, echeance)
    }

    // ----- Views -----

    pub fn admin(env: Env) -> Address {
        env.storage().instance().get(&Cle::Admin).unwrap()
    }

    pub fn routeur(env: Env) -> Address {
        env.storage().instance().get(&Cle::Routeur).unwrap()
    }

    pub fn en_pause(env: Env) -> bool {
        env.storage().instance().get(&Cle::Pause).unwrap_or(false)
    }

    pub fn vault_autorise(env: Env, vault: Address) -> bool {
        env.storage()
            .persistent()
            .get(&Cle::VaultAutorise(vault))
            .unwrap_or(false)
    }

    /// Extends to 30 days the instance, the code and the allowlist entry of the given vaults (those
    /// on the list). Public, no authorization: paid by the caller (a monthly OLTA script). Returns the
    /// number of allowlist entries extended.
    pub fn prolonger(env: Env, vaults: Vec<Address>) -> u32 {
        env.storage().instance().extend_ttl(TTL_CIBLE, TTL_CIBLE);
        let mut n = 0;
        for v in vaults.iter() {
            let cle = Cle::VaultAutorise(v);
            if env.storage().persistent().has(&cle) {
                env.storage()
                    .persistent()
                    .extend_ttl(&cle, TTL_CIBLE, TTL_CIBLE);
                n += 1;
            }
        }
        n
    }

    // ----- Administration (OLTA multisig). No power over funds: the combo holds none. -----

    /// Vault allowlist (first mainnet stage: OLTA vaults only).
    pub fn autoriser_vault(env: Env, vault: Address, autorise: bool) {
        exiger_admin(&env);
        let cle = Cle::VaultAutorise(vault.clone());
        if autorise {
            env.storage().persistent().set(&cle, &true);
            env.storage()
                .persistent()
                .extend_ttl(&cle, TTL_SEUIL, TTL_CIBLE);
        } else {
            env.storage().persistent().remove(&cle);
        }
        VaultAutorisation { vault, autorise }.publish(&env);
    }

    pub fn set_pause(env: Env, en_pause: bool) {
        exiger_admin(&env);
        env.storage().instance().set(&Cle::Pause, &en_pause);
        PauseModifiee { en_pause }.publish(&env);
    }

    pub fn proposer_admin(env: Env, nouvel_admin: Address) {
        exiger_admin(&env);
        env.storage()
            .instance()
            .set(&Cle::AdminPropose, &nouvel_admin);
    }

    pub fn accepter_admin(env: Env) -> Result<(), Erreur> {
        let s = env.storage().instance();
        let propose: Address = s.get(&Cle::AdminPropose).ok_or(Erreur::AucunAdminPropose)?;
        propose.require_auth();
        s.set(&Cle::Admin, &propose);
        s.remove(&Cle::AdminPropose);
        AdminChange { admin: propose }.publish(&env);
        Ok(())
    }
}

// ----- Engine shared by both variants -----

fn executer(
    env: &Env,
    utilisateur: &Address,
    paiements: &Vec<Paiement>,
    ordres: &Vec<OrdreVaultMulti>,
    echeance: u64,
) -> Result<Vec<ResultatVault>, Erreur> {
    // No TTL extension here: the user never pays the contract's rent.
    if ComboRouteur::en_pause(env.clone()) {
        return Err(Erreur::EnPause);
    }
    verifier_echeance(env, echeance)?;
    let attendus = verifier_paiements(env, paiements)?;
    verifier_ordres(env, ordres, &attendus)?;

    let moi = env.current_contract_address();
    // Starting balances of the combo for each touched token: the final invariant compares against them.
    let mut soldes_depart: Map<Address, i128> = Map::new(env);
    for p in paiements.iter() {
        soldes_depart.set(p.jeton.clone(), solde(env, &p.jeton, &moi));
    }
    for p in paiements.iter() {
        TokenClient::new(env, &p.jeton).transfer(utilisateur, &moi, &p.montant);
    }

    let routeur = SoroswapRouterClient::new(env, &ComboRouteur::routeur(env.clone()));
    let mut resultats = Vec::new(env);
    for o in ordres.iter() {
        resultats.push_back(traiter_vault(
            env,
            &routeur,
            &moi,
            utilisateur,
            &o,
            echeance,
            &mut soldes_depart,
        )?);
    }

    for (jeton, depart) in soldes_depart.iter() {
        if solde(env, &jeton, &moi) != depart {
            return Err(Erreur::SoldeResiduel);
        }
    }
    ComboExecute {
        utilisateur: utilisateur.clone(),
        paiements: paiements.clone(),
        resultats: resultats.clone(),
    }
    .publish(env);
    Ok(resultats)
}

fn traiter_vault(
    env: &Env,
    routeur: &SoroswapRouterClient,
    moi: &Address,
    utilisateur: &Address,
    o: &OrdreVaultMulti,
    echeance: u64,
    soldes_depart: &mut Map<Address, i128>,
) -> Result<ResultatVault, Erreur> {
    let vault = DefindexVaultClient::new(env, &o.vault);
    let actifs = vault.get_assets();
    let n = actifs.len();
    if n == 0 || n > MAX_ACTIFS_PAR_VAULT || o.swaps.len() != n {
        return Err(Erreur::NombreActifsIncoherent);
    }

    // 1. Swaps into each asset, output measured by balance (the return value is not trusted).
    let mut recus = Vec::new(env);
    for i in 0..n {
        let actif = actifs.get(i).unwrap().address;
        let s = o.swaps.get(i).unwrap();
        if s.chemin.last().unwrap() != actif {
            return Err(Erreur::CheminInvalide);
        }
        if !soldes_depart.contains_key(actif.clone()) {
            soldes_depart.set(actif.clone(), solde(env, &actif, moi));
        }
        let recu = if s.montant_entree == 0 {
            0
        } else if s.chemin.len() == 1 {
            s.montant_entree
        } else {
            echanger(env, routeur, moi, &s, echeance)?
        };
        recus.push_back(recu);
    }

    // 2. Amounts the vault will pull, computed as DeFindex does, then authorized at the exact amount.
    let fonds_detail = vault.fetch_total_managed_funds();
    if fonds_detail.len() != n {
        return Err(Erreur::DepotIncoherent);
    }
    let mut fonds = Vec::new(env);
    for i in 0..n {
        let f = fonds_detail.get(i).unwrap();
        if f.asset != actifs.get(i).unwrap().address {
            return Err(Erreur::DepotIncoherent);
        }
        fonds.push_back(f.total_amount);
    }
    let (a_deposer, _) = montants_depot(env, &fonds, &recus, vault.total_supply())?;
    let jeton_parts = TokenClient::new(env, &o.vault);
    let parts_avant = jeton_parts.balance(moi);
    // Caution: an `authorize_as_current_contract` authorization only covers the next
    // contract call made by the combo. No call may come in between before `deposit`.
    let mut autorisations = Vec::new(env);
    for i in 0..n {
        let m = a_deposer.get(i).unwrap();
        if m > 0 {
            autorisations.push_back(entree_transfert(
                env,
                &actifs.get(i).unwrap().address,
                moi,
                &o.vault,
                m,
            ));
        }
    }
    if !autorisations.is_empty() {
        env.authorize_as_current_contract(autorisations);
    }

    // 3. Deposit with from = combo and minimums = exact amounts, then shares measured by balance.
    vault.deposit(&recus, &a_deposer, moi, &false);
    let parts = jeton_parts
        .balance(moi)
        .checked_sub(parts_avant)
        .ok_or(Erreur::Debordement)?;
    if parts < o.parts_min {
        return Err(Erreur::PartsInsuffisantes);
    }
    jeton_parts.transfer(moi, utilisateur, &parts);

    // 4. Leftovers, in the asset itself: left to the vault under the signed threshold, returned otherwise.
    let mut reliquats = Vec::new(env);
    let mut laisses = Vec::new(env);
    for i in 0..n {
        let r = recus.get(i).unwrap() - a_deposer.get(i).unwrap();
        if r < 0 {
            return Err(Erreur::DepotIncoherent);
        }
        let mut laisse = 0;
        if r > 0 {
            let jeton = TokenClient::new(env, &actifs.get(i).unwrap().address);
            if r <= o.swaps.get(i).unwrap().reliquat_max_au_vault {
                jeton.transfer(moi, &o.vault, &r);
                laisse = r;
            } else {
                jeton.transfer(moi, utilisateur, &r);
            }
        }
        reliquats.push_back(r);
        laisses.push_back(laisse);
    }
    Ok(ResultatVault {
        vault: o.vault.clone(),
        parts,
        deposes: a_deposer,
        reliquats,
        laisses_au_vault: laisses,
    })
}

fn echanger(
    env: &Env,
    routeur: &SoroswapRouterClient,
    moi: &Address,
    s: &SwapActif,
    echeance: u64,
) -> Result<i128, Erreur> {
    let source = s.chemin.get(0).unwrap();
    let cible = s.chemin.last().unwrap();
    let avant = solde(env, &cible, moi);
    let paire = routeur.router_pair_for(&source, &s.chemin.get(1).unwrap());
    // Authorization valid for the next call only: the swap.
    env.authorize_as_current_contract(vec![
        env,
        entree_transfert(env, &source, moi, &paire, s.montant_entree),
    ]);
    routeur.swap_exact_tokens_for_tokens(
        &s.montant_entree,
        &s.sortie_min,
        &s.chemin,
        moi,
        &echeance,
    );
    let recu = solde(env, &cible, moi)
        .checked_sub(avant)
        .ok_or(Erreur::Debordement)?;
    if recu < s.sortie_min {
        return Err(Erreur::SortieInsuffisante);
    }
    Ok(recu)
}

/// Advance authorization of a `transfer(de, vers, montant)` (from, to, amount) called by another contract.
fn entree_transfert(
    env: &Env,
    jeton: &Address,
    de: &Address,
    vers: &Address,
    montant: i128,
) -> InvokerContractAuthEntry {
    InvokerContractAuthEntry::Contract(SubContractInvocation {
        context: ContractContext {
            contract: jeton.clone(),
            fn_name: Symbol::new(env, "transfer"),
            args: (de.clone(), vers.clone(), montant).into_val(env),
        },
        sub_invocations: vec![env],
    })
}

/// Amounts DeFindex will pull for `voulus` (desired amounts), and shares it will mint.
/// Rewrite of `vault/src/utils.rs::calculate_deposit_amounts_and_shares_to_mint` and of
/// `deposit.rs::process_deposit` (commit 529f7c50). If this computation diverges from the vault's,
/// the exact-amount authorization no longer matches and the whole transaction fails: a safe failure.
pub fn montants_depot(
    env: &Env,
    fonds: &Vec<i128>,
    voulus: &Vec<i128>,
    total_parts: i128,
) -> Result<(Vec<i128>, i128), Erreur> {
    let n = fonds.len();
    if n == 0 || n != voulus.len() {
        return Err(Erreur::DepotIncoherent);
    }
    if n == 1 {
        let v = voulus.get(0).unwrap();
        let parts = if total_parts == 0 {
            v
        } else {
            let f = fonds.get(0).unwrap();
            if f == 0 {
                return Err(Erreur::DepotImpossible);
            }
            total_parts.checked_mul(v).ok_or(Erreur::Debordement)? / f
        };
        return Ok((voulus.clone(), parts));
    }
    if total_parts == 0 {
        return Ok((voulus.clone(), somme(voulus)?));
    }
    for i in 0..n {
        let ri = fonds.get(i).unwrap();
        if ri == 0 {
            continue;
        }
        let vi = voulus.get(i).unwrap();
        if vi == 0 {
            // DeFindex fails (InsufficientAmount) as soon as it requires an asset whose desired amount is zero.
            return Err(Erreur::DepotImpossible);
        }
        let mut optimaux = Vec::new(env);
        let mut tient = true;
        for j in 0..n {
            let o = if j == i {
                vi
            } else {
                division_au_dessus(
                    fonds
                        .get(j)
                        .unwrap()
                        .checked_mul(vi)
                        .ok_or(Erreur::Debordement)?,
                    ri,
                )
            };
            if j != i && fonds.get(j).unwrap() != 0 && o > voulus.get(j).unwrap() {
                tient = false;
            }
            optimaux.push_back(o);
        }
        if tient {
            let parts = total_parts.checked_mul(vi).ok_or(Erreur::Debordement)? / ri;
            return Ok((optimaux, parts));
        }
    }
    Err(Erreur::DepotImpossible)
}

fn division_au_dessus(a: i128, b: i128) -> i128 {
    let q = a / b;
    if a % b != 0 {
        q + 1
    } else {
        q
    }
}

fn somme(v: &Vec<i128>) -> Result<i128, Erreur> {
    let mut s: i128 = 0;
    for x in v.iter() {
        s = s.checked_add(x).ok_or(Erreur::Debordement)?;
    }
    Ok(s)
}

fn somme_swaps(swaps: &Vec<SwapActif>) -> Result<i128, Erreur> {
    let mut s: i128 = 0;
    for x in swaps.iter() {
        s = s.checked_add(x.montant_entree).ok_or(Erreur::Debordement)?;
    }
    Ok(s)
}

fn solde(env: &Env, jeton: &Address, qui: &Address) -> i128 {
    TokenClient::new(env, jeton).balance(qui)
}

fn verifier_echeance(env: &Env, echeance: u64) -> Result<(), Erreur> {
    let maintenant = env.ledger().timestamp();
    // Same rule as Soroswap: rejected if now >= deadline.
    if maintenant >= echeance {
        return Err(Erreur::EcheanceDepassee);
    }
    if echeance - maintenant > HORIZON_ECHEANCE_S {
        return Err(Erreur::EcheanceTropLointaine);
    }
    Ok(())
}

fn verifier_paiements(env: &Env, paiements: &Vec<Paiement>) -> Result<Map<Address, i128>, Erreur> {
    if paiements.is_empty() || paiements.len() > MAX_JETONS_PAIEMENT {
        return Err(Erreur::PaiementsInvalides);
    }
    let mut attendus = Map::new(env);
    for p in paiements.iter() {
        if p.montant <= 0 {
            return Err(Erreur::MontantInvalide);
        }
        if attendus.contains_key(p.jeton.clone()) {
            return Err(Erreur::PaiementsInvalides);
        }
        attendus.set(p.jeton, p.montant);
    }
    Ok(attendus)
}

fn verifier_ordres(
    env: &Env,
    ordres: &Vec<OrdreVaultMulti>,
    attendus: &Map<Address, i128>,
) -> Result<(), Erreur> {
    if ordres.is_empty() {
        return Err(Erreur::OrdresVides);
    }
    if ordres.len() > MAX_VAULTS {
        return Err(Erreur::TropDeVaults);
    }
    let mut vus: Map<Address, bool> = Map::new(env);
    let mut consommes: Map<Address, i128> = Map::new(env);
    let mut jambes: u32 = 0;
    for o in ordres.iter() {
        if vus.contains_key(o.vault.clone()) {
            return Err(Erreur::VaultEnDouble);
        }
        vus.set(o.vault.clone(), true);
        if !ComboRouteur::vault_autorise(env.clone(), o.vault.clone()) {
            return Err(Erreur::VaultNonAutorise);
        }
        if o.parts_min <= 0 {
            return Err(Erreur::PartsMinNulles);
        }
        if o.swaps.is_empty() || o.swaps.len() > MAX_ACTIFS_PAR_VAULT {
            return Err(Erreur::NombreActifsIncoherent);
        }
        for s in o.swaps.iter() {
            if s.montant_entree < 0 || s.sortie_min < 0 || s.reliquat_max_au_vault < 0 {
                return Err(Erreur::MontantInvalide);
            }
            let l = s.chemin.len();
            if l == 0 || l > MAX_CHEMIN {
                return Err(Erreur::CheminInvalide);
            }
            // One leg per asset, plus one per hop beyond the first.
            jambes += if l > 2 { l - 1 } else { 1 };
            if jambes > MAX_JAMBES {
                return Err(Erreur::TropDeJambes);
            }
            let source = s.chemin.get(0).unwrap();
            if !attendus.contains_key(source.clone()) {
                return Err(Erreur::CheminInvalide);
            }
            if l > 1 {
                if s.chemin.last().unwrap() == source {
                    return Err(Erreur::CheminInvalide);
                }
                if s.montant_entree > 0 && s.sortie_min == 0 {
                    return Err(Erreur::SortieMinNulle);
                }
            }
            let deja = consommes.get(source.clone()).unwrap_or(0);
            consommes.set(
                source,
                deja.checked_add(s.montant_entree)
                    .ok_or(Erreur::Debordement)?,
            );
        }
    }
    for (jeton, montant) in attendus.iter() {
        if consommes.get(jeton).unwrap_or(0) != montant {
            return Err(Erreur::SommeIncoherente);
        }
    }
    Ok(())
}

/// Admin actions still extend the instance: the OLTA multisig pays for it.
fn exiger_admin(env: &Env) {
    env.storage().instance().extend_ttl(TTL_SEUIL, TTL_CIBLE);
    ComboRouteur::admin(env.clone()).require_auth();
}
