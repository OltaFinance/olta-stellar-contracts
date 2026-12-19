//! Test mocks, used only by `cargo test`. Never deployed.
//!
//! Deliberate choice: the exchanged types (SEP-40, DeFindex) are redefined here, independently of
//! the `interfaces` crate. If a field or a variant differs, XDR decoding fails in the
//! tests. The mocks therefore also cross-check the interfaces.
//!
//! Fidelity: each mock is an independent rewrite of the behaviour read in the public source that
//! matters for our contracts (authorisations, transfer order, rounding, error codes), nothing more.
//! Only the public ABI is mirrored. No third-party source code is included.
#![no_std]

pub mod oracle;
pub mod oracle_mediane;
pub mod paire;
pub mod routeur;
pub mod strategie;
pub mod vault;
