//! Price guard for DeFindex rebalances.
//!
//! The vault Manager (OLTA multisig) grants the RebalanceManager role to this contract
//! (`set_rebalance_manager(guard)`). The operator (an OLTA key or multisig) calls
//! `rebalancer(vault, instructions)` (rebalance). For each swap, the guard computes the expected
//! output from oracle-median, subtracts the allowed slippage, and raises the instruction's minimum
//! to that floor (`SwapExactIn`) or lowers the maximum input to that ceiling (`SwapExactOut`). The
//! vault and Soroswap then reject any swap below the floor: the whole transaction fails.
//!
//! DeFindex accepts a contract as RebalanceManager: the role is a plain address, and
//! `require_any_role` calls `caller.require_auth()`, which is satisfied when this contract is the
//! direct caller of the vault (`vault/src/access.rs`). Known limit: `rebalance` also accepts the
//! Manager. The Manager multisig can therefore rebalance without going through the guard. The guard
//! protects the routine path. It does not protect the Manager against itself.
//!
//! No code upgrade: to change the guard, a new one is deployed and the Manager grants it the role.
//! This contract holds no funds.
//!
//! Volume bound (added after the review of 21 November 2026): per vault, a volume bucket that
//! drains over 24 h. Each rebalance adds the oracle value of its swaps, in basis points of the
//! vault's oracle value. Above the cap (25% by default) the rebalance is rejected. A minimum delay
//! (1 h by default) separates two rebalances of the same vault. Both settings belong to the admin
//! and are bounded in the code. Effect: a stolen operator key can lose at most cap × slippage per
//! 24 h on average (25% × 1% = 0.25% of the vault value per day with the default settings). The
//! bucket drains continuously: over a sliding 24 h window, volume can reach 2 × cap (full bucket at
//! the start, plus what drained during the window), never more (invariant review of 22 November 2026).
//!
//! Invariant review of 22 November 2026 (property 8): the value of a swap is counted rounded up.
//! Previously each swap was counted rounded down: a tiny swap, or a swap split into pieces, could
//! count as zero and consume neither cap nor delay (shrunk case: reserve 6,605, price 12,286, eight
//! pieces: 0 points counted instead of 625). The vault value, in the denominator, stays rounded
//! down: both roundings go in the conservative direction.
//!
//! Storage rent (review of 21 November 2026): no operator path extends the instance TTL.
//! `prolonger()` (extend) is public, needs no authorisation and is paid by its caller (a monthly
//! OLTA script). The only entry the operator writes is the temporary volume bucket entry, for the
//! length of the window.
#![no_std]

use interfaces::defindex::{DefindexVaultClient, Instruction};
use interfaces::oracle::OracleMedianeClient;
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token::TokenClient,
    Address, Env, Map, Vec, I256,
};

#[cfg(test)]
mod test;
#[cfg(test)]
mod test_invariants;

pub const MAX_INSTRUCTIONS: u32 = 10;
/// Highest configurable slippage: 10%.
pub const GLISSEMENT_PLAFOND_BPS: u32 = 1_000;
const BPS: i128 = 10_000;
const DECIMALES_JETON_PLAFOND: u32 = 30;
/// Volume bucket window: 24 h.
pub const FENETRE_VOLUME_S: u64 = 86_400;
/// Setting bounds: cap from 1 to 10,000 basis points per window; delay from 0 to 7 days.
pub const VOLUME_PLAFOND_BPS: u32 = 10_000;
pub const DELAI_PLAFOND_S: u64 = 7 * 86_400;
/// Settings applied at deployment: 25% of the vault value per 24 h, 1 h between two rebalances.
pub const VOLUME_DEFAUT_BPS: u32 = 2_500;
pub const DELAI_DEFAUT_S: u64 = 3_600;
/// Assumed minimum ledger duration, used to size the temporary bucket entry (the network runs
/// 5 to 6 s ledgers: the entry lives slightly longer than the window, never shorter).
const LEDGER_S_MIN: u64 = 4;

const JOUR_LEDGERS: u32 = 17_280;
const TTL_SEUIL: u32 = 7 * JOUR_LEDGERS;
const TTL_CIBLE: u32 = 30 * JOUR_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Erreur {
    InstructionsVides = 1,
    TropDInstructions = 2,
    MontantInvalide = 3,
    EcheanceDepassee = 4,
    OracleIndisponible = 5,
    Debordement = 6,
    ParametresInvalides = 7,
    EnPause = 8,
    AucunAdminPropose = 9,
    JetonsIdentiques = 10,
    PlancherNul = 11,
    VolumeDepasse = 12,
    DelaiNonEcoule = 13,
    ValeurVaultNulle = 14,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Admin,
    AdminPropose,
    Operateur,
    Oracle,
    GlissementBps,
    Pause,
    VolumeMaxBps,
    DelaiMinS,
    /// Temporary entry: volume bucket of a vault.
    Suivi(Address),
}

/// Volume bucket of a vault: counted volume (basis points of the vault value) at time `maj`
/// (last update), and time of the last rebalance (`dernier`).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuiviVault {
    pub consomme_bps: i128,
    pub maj: u64,
    pub dernier: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LimitesModifiees {
    pub volume_max_bps: u32,
    pub delai_min_s: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminChange {
    #[topic]
    pub admin: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RebalanceGarde {
    #[topic]
    pub vault: Address,
    pub instructions: Vec<Instruction>,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReglageModifie {
    pub operateur: Address,
    pub oracle: Address,
    pub glissement_bps: u32,
    pub en_pause: bool,
}

#[contract]
pub struct GardeRebalance;

#[contractimpl]
impl GardeRebalance {
    pub fn __constructor(
        env: Env,
        admin: Address,
        operateur: Address,
        oracle: Address,
        glissement_bps: u32,
    ) -> Result<(), Erreur> {
        valider_glissement(glissement_bps)?;
        let s = env.storage().instance();
        s.set(&Cle::Admin, &admin);
        s.set(&Cle::Operateur, &operateur);
        s.set(&Cle::Oracle, &oracle);
        s.set(&Cle::GlissementBps, &glissement_bps);
        s.set(&Cle::Pause, &false);
        s.set(&Cle::VolumeMaxBps, &VOLUME_DEFAUT_BPS);
        s.set(&Cle::DelaiMinS, &DELAI_DEFAUT_S);
        Ok(())
    }

    /// Guarded rebalance. Returns the instructions actually sent to the vault.
    /// Extends no TTL: the operator never pays the contract's storage rent.
    pub fn rebalancer(
        env: Env,
        vault: Address,
        instructions: Vec<Instruction>,
    ) -> Result<Vec<Instruction>, Erreur> {
        Self::operateur(env.clone()).require_auth();
        let mut prix = Prix::new(&env, &Self::oracle(env.clone()));
        let gardees = garder_tout(&env, &mut prix, instructions)?;
        noter_volume(&env, &mut prix, &vault, &gardees)?;
        DefindexVaultClient::new(&env, &vault).rebalance(&env.current_contract_address(), &gardees);
        RebalanceGarde {
            vault,
            instructions: gardees.clone(),
        }
        .publish(&env);
        Ok(gardees)
    }

    /// Same transformation as `rebalancer`, without executing anything (a preview for the operator).
    /// Does not read the volume bucket: see `volume_disponible_bps`.
    pub fn apercu(env: Env, instructions: Vec<Instruction>) -> Result<Vec<Instruction>, Erreur> {
        let mut prix = Prix::new(&env, &Self::oracle(env.clone()));
        garder_tout(&env, &mut prix, instructions)
    }

    /// Extends the TTL of the instance and the code to 30 days. Public, no authorisation: paid by
    /// the caller (a monthly OLTA script). No other effect.
    pub fn prolonger(env: Env) {
        env.storage().instance().extend_ttl(TTL_CIBLE, TTL_CIBLE);
    }

    // ----- Views -----

    pub fn admin(env: Env) -> Address {
        env.storage().instance().get(&Cle::Admin).unwrap()
    }
    pub fn operateur(env: Env) -> Address {
        env.storage().instance().get(&Cle::Operateur).unwrap()
    }
    pub fn oracle(env: Env) -> Address {
        env.storage().instance().get(&Cle::Oracle).unwrap()
    }
    pub fn glissement_bps(env: Env) -> u32 {
        env.storage().instance().get(&Cle::GlissementBps).unwrap()
    }
    pub fn en_pause(env: Env) -> bool {
        env.storage().instance().get(&Cle::Pause).unwrap_or(false)
    }
    pub fn volume_max_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&Cle::VolumeMaxBps)
            .unwrap_or(VOLUME_DEFAUT_BPS)
    }
    pub fn delai_min_s(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&Cle::DelaiMinS)
            .unwrap_or(DELAI_DEFAUT_S)
    }
    /// Volume bucket of a vault (absent: no rebalance within the window).
    pub fn suivi(env: Env, vault: Address) -> Option<SuiviVault> {
        env.storage().temporary().get(&Cle::Suivi(vault))
    }
    /// Volume still allowed now for this vault, in basis points of its value.
    pub fn volume_disponible_bps(env: Env, vault: Address) -> i128 {
        let max = Self::volume_max_bps(env.clone()) as i128;
        max - consomme_maintenant(&env, &vault, max)
    }

    // ----- Administration (OLTA multisig) -----

    pub fn set_operateur(env: Env, operateur: Address) {
        exiger_admin(&env);
        env.storage().instance().set(&Cle::Operateur, &operateur);
        publier_reglages(&env);
    }

    pub fn set_oracle(env: Env, oracle: Address) {
        exiger_admin(&env);
        env.storage().instance().set(&Cle::Oracle, &oracle);
        publier_reglages(&env);
    }

    pub fn set_glissement(env: Env, glissement_bps: u32) -> Result<(), Erreur> {
        exiger_admin(&env);
        valider_glissement(glissement_bps)?;
        env.storage()
            .instance()
            .set(&Cle::GlissementBps, &glissement_bps);
        publier_reglages(&env);
        Ok(())
    }

    pub fn set_pause(env: Env, en_pause: bool) {
        exiger_admin(&env);
        env.storage().instance().set(&Cle::Pause, &en_pause);
        publier_reglages(&env);
    }

    /// Volume cap per 24 h (1 to 10,000 basis points of the vault value) and delay between two
    /// rebalances of the same vault (0 to 7 days).
    pub fn set_limites(env: Env, volume_max_bps: u32, delai_min_s: u64) -> Result<(), Erreur> {
        exiger_admin(&env);
        if volume_max_bps == 0
            || volume_max_bps > VOLUME_PLAFOND_BPS
            || delai_min_s > DELAI_PLAFOND_S
        {
            return Err(Erreur::ParametresInvalides);
        }
        let s = env.storage().instance();
        s.set(&Cle::VolumeMaxBps, &volume_max_bps);
        s.set(&Cle::DelaiMinS, &delai_min_s);
        LimitesModifiees {
            volume_max_bps,
            delai_min_s,
        }
        .publish(&env);
        Ok(())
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

// ----- Prices read once per call -----

struct Prix<'a> {
    oracle: OracleMedianeClient<'a>,
    cache: Map<Address, i128>,
}

impl<'a> Prix<'a> {
    fn new(env: &'a Env, oracle: &Address) -> Self {
        Prix {
            oracle: OracleMedianeClient::new(env, oracle),
            cache: Map::new(env),
        }
    }
    fn de(&mut self, jeton: &Address) -> Result<i128, Erreur> {
        if let Some(p) = self.cache.get(jeton.clone()) {
            return Ok(p);
        }
        let p = prix(&self.oracle, jeton)?;
        self.cache.set(jeton.clone(), p);
        Ok(p)
    }
}

fn garder_tout(
    env: &Env,
    prix: &mut Prix,
    instructions: Vec<Instruction>,
) -> Result<Vec<Instruction>, Erreur> {
    if GardeRebalance::en_pause(env.clone()) {
        return Err(Erreur::EnPause);
    }
    if instructions.is_empty() {
        return Err(Erreur::InstructionsVides);
    }
    if instructions.len() > MAX_INSTRUCTIONS {
        return Err(Erreur::TropDInstructions);
    }
    let g = GardeRebalance::glissement_bps(env.clone()) as i128;
    let maintenant = env.ledger().timestamp();
    let mut r = Vec::new(env);
    for ins in instructions.iter() {
        r.push_back(garder(env, prix, g, maintenant, ins)?);
    }
    Ok(r)
}

// ----- Volume bucket -----

/// Volume still counted now: the bucket drains by `max` basis points per 24 h window.
fn consomme_maintenant(env: &Env, vault: &Address, max: i128) -> i128 {
    let Some(s): Option<SuiviVault> = env.storage().temporary().get(&Cle::Suivi(vault.clone()))
    else {
        return 0;
    };
    let ecoule = env.ledger().timestamp().saturating_sub(s.maj) as i128;
    let vidange = max.saturating_mul(ecoule) / FENETRE_VOLUME_S as i128;
    (s.consomme_bps - vidange).max(0)
}

/// Adds the oracle value of the guarded swaps to the vault's bucket; rejects above the cap or
/// before the minimum delay has elapsed. Vault value = Σ quantity × price, read before the rebalance.
fn noter_volume(
    env: &Env,
    prix: &mut Prix,
    vault: &Address,
    gardees: &Vec<Instruction>,
) -> Result<(), Erreur> {
    let maintenant = env.ledger().timestamp();
    let cle = Cle::Suivi(vault.clone());
    let precedent: Option<SuiviVault> = env.storage().temporary().get(&cle);
    let delai = GardeRebalance::delai_min_s(env.clone());
    if let Some(p) = &precedent {
        if maintenant < p.dernier.saturating_add(delai) {
            return Err(Erreur::DelaiNonEcoule);
        }
    }
    let mut volume: i128 = 0;
    for ins in gardees.iter() {
        // Rounded up: a swap counts at least one price unit, and splitting a swap into several
        // instructions never reduces the counted volume.
        let v = match ins {
            Instruction::SwapExactIn(a, _, entree, _, _) => {
                valeur_au_dessus(env, prix, &a, entree)?
            }
            Instruction::SwapExactOut(_, b, sortie, _, _) => {
                valeur_au_dessus(env, prix, &b, sortie)?
            }
            Instruction::Unwind(_, _) | Instruction::Invest(_, _) => 0,
        };
        volume = volume.checked_add(v).ok_or(Erreur::Debordement)?;
    }
    if volume == 0 {
        return Ok(()); // no swap: neither cap nor delay consumed
    }
    let mut valeur_vault: i128 = 0;
    for f in DefindexVaultClient::new(env, vault)
        .fetch_total_managed_funds()
        .iter()
    {
        if f.total_amount > 0 {
            valeur_vault = valeur_vault
                .checked_add(valeur(env, prix, &f.asset, f.total_amount)?)
                .ok_or(Erreur::Debordement)?;
        }
    }
    if valeur_vault <= 0 {
        return Err(Erreur::ValeurVaultNulle);
    }
    // Rounded up: a rebalance never counts for less than its real share.
    let num = volume.checked_mul(BPS).ok_or(Erreur::Debordement)?;
    let bps = num / valeur_vault + if num % valeur_vault != 0 { 1 } else { 0 };
    let max = GardeRebalance::volume_max_bps(env.clone()) as i128;
    let total = consomme_maintenant(env, vault, max)
        .checked_add(bps)
        .ok_or(Erreur::Debordement)?;
    if total > max {
        return Err(Erreur::VolumeDepasse);
    }
    env.storage().temporary().set(
        &cle,
        &SuiviVault {
            consomme_bps: total,
            maj: maintenant,
            dernier: maintenant,
        },
    );
    let ttl = FENETRE_VOLUME_S.max(delai).div_ceil(LEDGER_S_MIN) as u32;
    env.storage().temporary().extend_ttl(&cle, ttl, ttl);
    Ok(())
}

/// Oracle value of `montant` (amount) of the token, in oracle price units (division rounds down).
/// Used for the vault value (the volume denominator: rounding down is conservative).
fn valeur(env: &Env, prix: &mut Prix, jeton: &Address, montant: i128) -> Result<i128, Erreur> {
    let (num, den) = valeur_fraction(env, prix, jeton, montant)?;
    num.div(&den).to_i128().ok_or(Erreur::Debordement)
}

/// Same value, division rounds up. Used for the volume of a swap (the numerator: rounding up is conservative).
fn valeur_au_dessus(
    env: &Env,
    prix: &mut Prix,
    jeton: &Address,
    montant: i128,
) -> Result<i128, Erreur> {
    let (num, den) = valeur_fraction(env, prix, jeton, montant)?;
    let q = num.div(&den);
    let reste_nul = q.mul(&den) == num;
    let q = if reste_nul {
        q
    } else {
        q.add(&I256::from_i32(env, 1))
    };
    q.to_i128().ok_or(Erreur::Debordement)
}

/// amount × price / 10^token decimals, in 256 bits, as (numerator, denominator).
fn valeur_fraction(
    env: &Env,
    prix: &mut Prix,
    jeton: &Address,
    montant: i128,
) -> Result<(I256, I256), Erreur> {
    let p = prix.de(jeton)?;
    let d = TokenClient::new(env, jeton).decimals();
    if d > DECIMALES_JETON_PLAFOND {
        return Err(Erreur::Debordement);
    }
    Ok((
        I256::from_i128(env, montant).mul(&I256::from_i128(env, p)),
        I256::from_i128(env, 10).pow(d),
    ))
}

// ----- Guarding one instruction -----

fn garder(
    env: &Env,
    oracle: &mut Prix,
    g: i128,
    maintenant: u64,
    ins: Instruction,
) -> Result<Instruction, Erreur> {
    match ins {
        // No price involved: a move between the vault and a strategy of the same asset.
        Instruction::Unwind(_, _) | Instruction::Invest(_, _) => Ok(ins),
        Instruction::SwapExactIn(a, b, entree, min, echeance) => {
            verifier_swap(&a, &b, entree, min, echeance, maintenant)?;
            let attendu = convertir(env, oracle, &a, &b, entree)?;
            let plancher = mul_div(env, attendu, BPS - g, BPS)?;
            if plancher <= 0 {
                return Err(Erreur::PlancherNul);
            }
            Ok(Instruction::SwapExactIn(
                a,
                b,
                entree,
                min.max(plancher),
                echeance,
            ))
        }
        Instruction::SwapExactOut(a, b, sortie, entree_max, echeance) => {
            verifier_swap(&a, &b, sortie, entree_max, echeance, maintenant)?;
            // Fair cost of the wanted output in the input token, plus the allowed slippage.
            let cout = convertir(env, oracle, &b, &a, sortie)?;
            let plafond = mul_div(env, cout, BPS + g, BPS)?;
            if plafond <= 0 {
                return Err(Erreur::PlancherNul);
            }
            Ok(Instruction::SwapExactOut(
                a,
                b,
                sortie,
                entree_max.min(plafond),
                echeance,
            ))
        }
    }
}

fn verifier_swap(
    a: &Address,
    b: &Address,
    montant: i128,
    borne: i128,
    echeance: u64,
    maintenant: u64,
) -> Result<(), Erreur> {
    if a == b {
        return Err(Erreur::JetonsIdentiques);
    }
    if montant <= 0 || borne < 0 {
        return Err(Erreur::MontantInvalide);
    }
    if maintenant >= echeance {
        return Err(Erreur::EcheanceDepassee);
    }
    Ok(())
}

/// Converts `montant` (amount) of token `de` (from) into token `vers` (to) at oracle prices:
/// amount × price(de) × 10^dec(vers) / (price(vers) × 10^dec(de)), division rounds down, in 256 bits.
fn convertir(
    env: &Env,
    oracle: &mut Prix,
    de: &Address,
    vers: &Address,
    montant: i128,
) -> Result<i128, Erreur> {
    let p_de = oracle.de(de)?;
    let p_vers = oracle.de(vers)?;
    let d_de = TokenClient::new(env, de).decimals();
    let d_vers = TokenClient::new(env, vers).decimals();
    if d_de > DECIMALES_JETON_PLAFOND || d_vers > DECIMALES_JETON_PLAFOND {
        return Err(Erreur::Debordement);
    }
    let dix = I256::from_i128(env, 10);
    let num = I256::from_i128(env, montant)
        .mul(&I256::from_i128(env, p_de))
        .mul(&dix.pow(d_vers));
    let den = I256::from_i128(env, p_vers).mul(&dix.pow(d_de));
    num.div(&den).to_i128().ok_or(Erreur::Debordement)
}

fn prix(oracle: &OracleMedianeClient, jeton: &Address) -> Result<i128, Erreur> {
    match oracle.try_price(jeton) {
        Ok(Ok((p, _))) if p > 0 => Ok(p),
        _ => Err(Erreur::OracleIndisponible),
    }
}

fn mul_div(env: &Env, a: i128, b: i128, c: i128) -> Result<i128, Erreur> {
    I256::from_i128(env, a)
        .mul(&I256::from_i128(env, b))
        .div(&I256::from_i128(env, c))
        .to_i128()
        .ok_or(Erreur::Debordement)
}

fn valider_glissement(g: u32) -> Result<(), Erreur> {
    if g == 0 || g > GLISSEMENT_PLAFOND_BPS {
        Err(Erreur::ParametresInvalides)
    } else {
        Ok(())
    }
}

/// Admin actions still extend the instance TTL: the OLTA multisig pays for it, never an operator
/// or a user.
fn exiger_admin(env: &Env) {
    env.storage().instance().extend_ttl(TTL_SEUIL, TTL_CIBLE);
    GardeRebalance::admin(env.clone()).require_auth();
}

fn publier_reglages(env: &Env) {
    ReglageModifie {
        operateur: GardeRebalance::operateur(env.clone()),
        oracle: GardeRebalance::oracle(env.clone()),
        glissement_bps: GardeRebalance::glissement_bps(env.clone()),
        en_pause: GardeRebalance::en_pause(env.clone()),
    }
    .publish(env);
}
