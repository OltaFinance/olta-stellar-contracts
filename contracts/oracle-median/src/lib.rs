//! OLTA median oracle on Soroban (design decided on 9 November 2026: median of Reflector and RedStone).
//!
//! For a given token, the contract reads two SEP-40 feeds (Reflector, RedStone), scales both prices
//! to the same number of decimals, rejects a stale or future price, rejects the pair if the two
//! sources diverge by more than the bound, then returns the median (the mean of two values) and the
//! timestamp of the older reading. Any anomaly makes the call fail with an explicit error code: the
//! contract never returns a doubtful price (fail closed).
//!
//! Kept alternative (specified and implemented, off by default): an asset can be configured with
//! Reflector only (`redstone: SourceRedstone::Aucune`), by explicit admin decision. Real case as of
//! 25 October 2026: EURC has no RedStone feed on testnet.
//!
//! The admin is meant to be the OLTA multisig. It sets the feeds, the parameters and the pause, and
//! can upgrade the code (`upgrade`). It never touches funds: this contract holds none. It does choose
//! the sources and the code, so it can make the oracle return any price (noted in the review of
//! 21 November 2026). Every change publishes an event (`FluxModifie`, `AdminChange`, `CodeMisAJour`).
//!
//! Storage rent (review of 21 November 2026): reads (`price`, `lecture`) no longer extend any TTL.
//! `prolonger(actifs)` (extend) is public, needs no authorisation and is paid by its caller
//! (a monthly OLTA script).
#![no_std]

use interfaces::sep40::{Asset, Sep40Client};
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, Address, BytesN,
    ContractExecutable, Env, Vec,
};

#[cfg(test)]
mod test;
#[cfg(test)]
mod test_invariants;

/// Tolerance for an oracle timestamp ahead of the ledger (off-chain clocks).
pub const TOLERANCE_FUTUR_S: u64 = 30;
/// Highest configurable maximum age: 7 days. Anything above is an input error.
pub const AGE_MAX_PLAFOND_S: u64 = 7 * 24 * 3600;
/// Highest configurable divergence between sources: 50%.
pub const ECART_PLAFOND_BPS: u32 = 5_000;
/// Highest number of output decimals.
pub const DECIMALES_PLAFOND: u32 = 18;
/// Source decimals above which a price is rejected (10^38 overflows i128).
pub const DECIMALES_SOURCE_PLAFOND: u32 = 30;

const JOUR_LEDGERS: u32 = 17_280;
const TTL_SEUIL: u32 = 7 * JOUR_LEDGERS;
const TTL_CIBLE: u32 = 30 * JOUR_LEDGERS;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Erreur {
    ActifInconnu = 1,
    PrixAbsentReflector = 2,
    PrixAbsentRedstone = 3,
    SourceReflectorEnErreur = 4,
    SourceRedstoneEnErreur = 5,
    PrixInvalide = 6,
    PrixPerimeReflector = 7,
    PrixPerimeRedstone = 8,
    HorodatageFutur = 9,
    EcartTropGrand = 10,
    DecimalesInvalides = 11,
    Debordement = 12,
    ParametresInvalides = 13,
    EnPause = 14,
    AucunAdminPropose = 15,
}

/// A feed: a SEP-40 contract and the asset key inside that contract.
/// Testnet example (25 October 2026): Reflector Pulse CEX + `Other(XLM)`; RedStone SEP-40 + `Stellar(<SAC XLM>)`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Source {
    pub contrat: Address,
    pub actif: Asset,
}

/// Second source of a token. `Aucune` (none) = single-source mode, an explicit admin choice.
/// (An `Option<Source>` field does not convert to ScVal with soroban-sdk 29.0.1, hence an explicit enum.)
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceRedstone {
    Aucune,
    Flux(Source),
}

/// Configuration of a token.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FluxActif {
    pub reflector: Source,
    pub redstone: SourceRedstone,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Parametres {
    /// Maximum age of a Reflector price (300 s update round measured on 25 October 2026: use at least 330 s).
    pub age_max_reflector_s: u64,
    /// Maximum age of a RedStone price (12 h heartbeat measured on testnet, 24 h announced).
    pub age_max_redstone_s: u64,
    /// Maximum divergence between the two sources, in basis points of the smaller price.
    pub ecart_max_bps: u32,
    /// Decimals of the returned prices.
    pub decimales: u32,
}

/// Details of a reading, for transparency and logs.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Lecture {
    pub prix: i128,
    pub horodatage: u64,
    pub decimales: u32,
    pub sources: u32,
    pub prix_reflector: i128,
    pub horodatage_reflector: u64,
    /// 0 in single-source mode.
    pub prix_redstone: i128,
    /// 0 in single-source mode.
    pub horodatage_redstone: u64,
}

#[contracttype]
#[derive(Clone)]
enum Cle {
    Admin,
    AdminPropose,
    Parametres,
    Pause,
    Flux(Address),
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FluxModifie {
    #[topic]
    pub actif: Address,
    pub flux: FluxActif,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FluxRetire {
    #[topic]
    pub actif: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParametresModifies {
    pub parametres: Parametres,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PauseModifiee {
    pub en_pause: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminPropose {
    #[topic]
    pub propose: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminChange {
    #[topic]
    pub admin: Address,
}

/// Published on every code upgrade: the basis for an "oracle code changed" alert.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodeMisAJour {
    pub wasm: BytesN<32>,
}

#[contract]
pub struct OracleMediane;

#[contractimpl]
impl OracleMediane {
    /// Constructor: sets the admin (OLTA multisig) and the parameters. Feeds are added afterwards.
    pub fn __constructor(env: Env, admin: Address, parametres: Parametres) -> Result<(), Erreur> {
        valider_parametres(&parametres)?;
        let s = env.storage().instance();
        s.set(&Cle::Admin, &admin);
        s.set(&Cle::Parametres, &parametres);
        s.set(&Cle::Pause, &false);
        Ok(())
    }

    // ----- Reads -----

    /// Median price of the token and timestamp of the older of the two readings.
    pub fn price(env: Env, asset: Address) -> Result<(i128, u64), Erreur> {
        let l = Self::lecture(env, asset)?;
        Ok((l.prix, l.horodatage))
    }

    /// Same computation as `price`, with the details of both sources.
    /// Extends no TTL: a reader never pays the contract's storage rent.
    pub fn lecture(env: Env, asset: Address) -> Result<Lecture, Erreur> {
        if lire_pause(&env) {
            return Err(Erreur::EnPause);
        }
        let flux = lire_flux(&env, &asset).ok_or(Erreur::ActifInconnu)?;
        let p = lire_parametres(&env);
        let maintenant = env.ledger().timestamp();

        let (pa, ta) = lire_source(
            &env,
            &flux.reflector,
            p.age_max_reflector_s,
            p.decimales,
            maintenant,
            ErreursSource {
                absent: Erreur::PrixAbsentReflector,
                en_erreur: Erreur::SourceReflectorEnErreur,
                perime: Erreur::PrixPerimeReflector,
            },
        )?;

        let SourceRedstone::Flux(src_b) = flux.redstone else {
            return Ok(Lecture {
                prix: pa,
                horodatage: ta,
                decimales: p.decimales,
                sources: 1,
                prix_reflector: pa,
                horodatage_reflector: ta,
                prix_redstone: 0,
                horodatage_redstone: 0,
            });
        };

        let (pb, tb) = lire_source(
            &env,
            &src_b,
            p.age_max_redstone_s,
            p.decimales,
            maintenant,
            ErreursSource {
                absent: Erreur::PrixAbsentRedstone,
                en_erreur: Erreur::SourceRedstoneEnErreur,
                perime: Erreur::PrixPerimeRedstone,
            },
        )?;

        if ecart_depasse(pa, pb, p.ecart_max_bps)? {
            return Err(Erreur::EcartTropGrand);
        }
        Ok(Lecture {
            prix: mediane_de_deux(pa, pb)?,
            horodatage: ta.min(tb),
            decimales: p.decimales,
            sources: 2,
            prix_reflector: pa,
            horodatage_reflector: ta,
            prix_redstone: pb,
            horodatage_redstone: tb,
        })
    }

    pub fn decimals(env: Env) -> u32 {
        lire_parametres(&env).decimales
    }

    pub fn admin(env: Env) -> Address {
        lire_admin(&env)
    }

    pub fn parametres(env: Env) -> Parametres {
        lire_parametres(&env)
    }

    pub fn flux(env: Env, asset: Address) -> Option<FluxActif> {
        lire_flux(&env, &asset)
    }

    pub fn en_pause(env: Env) -> bool {
        lire_pause(&env)
    }

    /// Extends to 30 days the TTL of the instance, the code and the feeds of the given assets (those that exist).
    /// Public, no authorisation: paid by the caller. Returns the number of feeds extended.
    pub fn prolonger(env: Env, actifs: Vec<Address>) -> u32 {
        env.storage().instance().extend_ttl(TTL_CIBLE, TTL_CIBLE);
        let mut n = 0;
        for a in actifs.iter() {
            let cle = Cle::Flux(a);
            if env.storage().persistent().has(&cle) {
                env.storage()
                    .persistent()
                    .extend_ttl(&cle, TTL_CIBLE, TTL_CIBLE);
                n += 1;
            }
        }
        n
    }

    // ----- Administration (OLTA multisig) -----

    pub fn set_flux(env: Env, asset: Address, flux: FluxActif) {
        exiger_admin(&env);
        let cle = Cle::Flux(asset.clone());
        env.storage().persistent().set(&cle, &flux);
        env.storage()
            .persistent()
            .extend_ttl(&cle, TTL_SEUIL, TTL_CIBLE);
        FluxModifie { actif: asset, flux }.publish(&env);
    }

    pub fn retirer_flux(env: Env, asset: Address) {
        exiger_admin(&env);
        env.storage().persistent().remove(&Cle::Flux(asset.clone()));
        FluxRetire { actif: asset }.publish(&env);
    }

    pub fn set_parametres(env: Env, parametres: Parametres) -> Result<(), Erreur> {
        exiger_admin(&env);
        valider_parametres(&parametres)?;
        env.storage().instance().set(&Cle::Parametres, &parametres);
        ParametresModifies { parametres }.publish(&env);
        Ok(())
    }

    /// Pause: `price` fails with `EnPause` (paused). Contracts that depend on it stop with it.
    pub fn set_pause(env: Env, en_pause: bool) {
        exiger_admin(&env);
        env.storage().instance().set(&Cle::Pause, &en_pause);
        PauseModifiee { en_pause }.publish(&env);
    }

    /// Two-step admin change: the admin proposes, the new admin accepts with its own signature.
    pub fn proposer_admin(env: Env, nouvel_admin: Address) {
        exiger_admin(&env);
        env.storage()
            .instance()
            .set(&Cle::AdminPropose, &nouvel_admin);
        AdminPropose {
            propose: nouvel_admin,
        }
        .publish(&env);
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

    /// Code upgrade by the admin. Deliberate choice: the oracle can be fixed without changing its address.
    pub fn upgrade(env: Env, nouveau_wasm: BytesN<32>) {
        exiger_admin(&env);
        env.deployer()
            .update_current_contract(ContractExecutable::Wasm(nouveau_wasm.clone()));
        CodeMisAJour { wasm: nouveau_wasm }.publish(&env);
    }
}

// ----- Internal functions -----

struct ErreursSource {
    absent: Erreur,
    en_erreur: Erreur,
    perime: Erreur,
}

fn lire_source(
    env: &Env,
    src: &Source,
    age_max_s: u64,
    decimales_cible: u32,
    maintenant: u64,
    e: ErreursSource,
) -> Result<(i128, u64), Erreur> {
    let client = Sep40Client::new(env, &src.contrat);
    // try_: a failing source does not abort the call without a code; a named error is returned instead.
    let releve = match client.try_lastprice(&src.actif) {
        Ok(Ok(Some(r))) => r,
        Ok(Ok(None)) => return Err(e.absent),
        _ => return Err(e.en_erreur),
    };
    let decimales_source = match client.try_decimals() {
        Ok(Ok(d)) => d,
        _ => return Err(e.en_erreur),
    };
    if releve.price <= 0 {
        return Err(Erreur::PrixInvalide);
    }
    if releve.timestamp > maintenant.saturating_add(TOLERANCE_FUTUR_S) {
        return Err(Erreur::HorodatageFutur);
    }
    if maintenant.saturating_sub(releve.timestamp) > age_max_s {
        return Err(e.perime);
    }
    let prix = normaliser(releve.price, decimales_source, decimales_cible)?;
    Ok((prix, releve.timestamp))
}

/// Scales a price from `de` (from) decimals to `vers` (to) decimals. Division rounds down.
pub fn normaliser(prix: i128, de: u32, vers: u32) -> Result<i128, Erreur> {
    if de > DECIMALES_SOURCE_PLAFOND || vers > DECIMALES_PLAFOND {
        return Err(Erreur::DecimalesInvalides);
    }
    let r = if de == vers {
        prix
    } else if de < vers {
        let f = 10i128.checked_pow(vers - de).ok_or(Erreur::Debordement)?;
        prix.checked_mul(f).ok_or(Erreur::Debordement)?
    } else {
        let f = 10i128.checked_pow(de - vers).ok_or(Erreur::Debordement)?;
        prix / f
    };
    if r <= 0 {
        // Price too small for the requested precision: reject it rather than return 0.
        return Err(Erreur::PrixInvalide);
    }
    Ok(r)
}

/// True if |a - b| exceeds `bps` basis points of the smaller of the two (a, b > 0).
pub fn ecart_depasse(a: i128, b: i128, bps: u32) -> Result<bool, Erreur> {
    let ecart = if a > b { a - b } else { b - a };
    let plus_petit = a.min(b);
    let gauche = ecart.checked_mul(10_000).ok_or(Erreur::Debordement)?;
    let droite = plus_petit
        .checked_mul(bps as i128)
        .ok_or(Erreur::Debordement)?;
    Ok(gauche > droite)
}

/// Median of two values = their mean, rounded down.
pub fn mediane_de_deux(a: i128, b: i128) -> Result<i128, Erreur> {
    Ok(a.checked_add(b).ok_or(Erreur::Debordement)? / 2)
}

fn valider_parametres(p: &Parametres) -> Result<(), Erreur> {
    let ok = p.age_max_reflector_s > 0
        && p.age_max_reflector_s <= AGE_MAX_PLAFOND_S
        && p.age_max_redstone_s > 0
        && p.age_max_redstone_s <= AGE_MAX_PLAFOND_S
        && p.ecart_max_bps > 0
        && p.ecart_max_bps <= ECART_PLAFOND_BPS
        && p.decimales <= DECIMALES_PLAFOND;
    if ok {
        Ok(())
    } else {
        Err(Erreur::ParametresInvalides)
    }
}

/// Admin actions still extend the instance TTL: the OLTA multisig pays for it.
fn exiger_admin(env: &Env) {
    env.storage().instance().extend_ttl(TTL_SEUIL, TTL_CIBLE);
    lire_admin(env).require_auth();
}

fn lire_admin(env: &Env) -> Address {
    env.storage().instance().get(&Cle::Admin).unwrap()
}

fn lire_parametres(env: &Env) -> Parametres {
    env.storage().instance().get(&Cle::Parametres).unwrap()
}

fn lire_pause(env: &Env) -> bool {
    env.storage().instance().get(&Cle::Pause).unwrap_or(false)
}

fn lire_flux(env: &Env, asset: &Address) -> Option<FluxActif> {
    env.storage().persistent().get(&Cle::Flux(asset.clone()))
}
