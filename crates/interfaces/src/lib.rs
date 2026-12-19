//! Interfaces of the third-party contracts called by OLTA contracts.
//!
//! Each type reproduces field by field the public interface of the cited source, so that
//! the XDR encoding is identical. Only the public ABI is reproduced (type, field, variant
//! names and error codes). No third-party source code is included.
//! The Rust name of a type does not affect the encoding; field and variant names do.
//! Never rename a field here.
//!
//! Sources read on 21 November 2026:
//! - DeFindex: github.com/defindex-io/stellar-contracts, commit 529f7c50 (25 October 2026),
//!   `vault/src/models.rs`, `common/src/models.rs`, `vault/src/lib.rs`. The `vault/src` directory
//!   is identical to github.com/paltalabs/defindex commit a0fcabfa (`apps/contracts/vault/src`).
//! - Soroswap: github.com/soroswap/core, commit 6eade008 (6 September 2026), `contracts/router/src/lib.rs`.
//! - SEP-40: Reflector github.com/reflector-network/reflector-contract commit b006d297
//!   (`oracle/src/types.rs`, v7.1.0); RedStone github.com/redstone-finance/redstone-oracles-monorepo
//!   commit 251d6a41 (`packages/stellar-connector/stellar/contracts/redstone-sep-40`, crate sep-40-oracle 1.0.0).
#![no_std]

pub mod defindex;
pub mod oracle;
pub mod sep40;
pub mod soroswap;
