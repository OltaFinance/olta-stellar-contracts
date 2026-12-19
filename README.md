# olta-stellar-contracts

Soroban smart contracts for OLTA basket vaults on Stellar.

An OLTA basket is a DeFindex vault that holds several assets. DeFindex does the vault work: deposits, withdrawals, shares and rebalance instructions. The contracts in this repository sit around those vaults:

| Contract | Folder | What it does |
|---|---|---|
| Oracle median | [`contracts/oracle-median`](contracts/oracle-median) | Returns the median of two SEP-40 price feeds, Reflector and RedStone. Refuses stale prices, prices from the future, sources that disagree beyond a set bound and zero or negative prices. |
| Combo router | [`contracts/combo-router`](contracts/combo-router) | One payment buys shares of several vaults in one transaction. It swaps through Soroswap, deposits into each vault and sends the shares to the buyer. All or nothing. It keeps no balance and charges no OLTA fee. |
| Rebalance guard | [`contracts/rebalance-guard`](contracts/rebalance-guard) | Holds the RebalanceManager role of a vault. It forwards rebalance instructions only with a minimum received computed from the oracle median, and caps the volume per 24 hours with a cooldown between rebalances. |

## Status

- **Testnet only.** The contracts run on the Stellar testnet with throwaway keys. The test tokens here have no value. Public mainnet is planned for 2027.
- **Unaudited.** No contract in this repository has been audited. An independent audit is planned before any mainnet use.
- **Work in progress.** Interfaces may change before the audit.

## Architecture

The full technical description (components, diagrams, invariants, threat model, testnet versus mainnet) is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). The overview below is a short map.

```text
                 user wallet
                      |
                      | signs one call: combo(...) and one token transfer
                      v
              +----------------+      swaps       +------------------+
              |  combo-router  | ---------------> |  Soroswap router |
              +----------------+                  +------------------+
                      |
                      | deposit (exact amounts, authorized by the router itself)
                      v
   +------------------------------------------------+
   |        DeFindex vaults (one per basket)         |
   |  roles: Manager and EmergencyManager =          |
   |  OLTA multisig; RebalanceManager = guard        |
   +------------------------------------------------+
                      ^
                      | rebalance(instructions with an oracle floor)
              +-------------------+
              |  rebalance-guard  | <---- operator key asks for a rebalance
              +-------------------+
                      |
                      | price(asset)
                      v
              +-------------------+       +-------------------------+
              |   oracle-median   | ----> | Reflector (SEP-40 feed) |
              |                   | ----> | RedStone (SEP-40 feed)  |
              +-------------------+       +-------------------------+
```

Key design points:

- **The user signs only what is known at signing time.** The combo router deposits in its own name and then transfers the shares. The user authorizes the `combo` call and one transfer of the payment token. The vault pulls amounts that depend on swap results, so a user signature on those amounts would break at the slightest price move.
- **The guard does not hold assets.** DeFindex only swaps between the assets of a vault and back into the same vault. The guard tightens the minimum received of each swap against the oracle and refuses when the oracle is unavailable.
- **Known limit.** A DeFindex vault Manager can also call `rebalance` directly, without the guard. The Manager role is therefore meant for a multisig with a high threshold, reserved for role changes.
- **No pause blocks a withdrawal.** Pausing the oracle, the router or the guard stops new purchases or rebalances. Withdrawals go straight to the DeFindex vault and stay possible.
- **Admin changes take two steps.** `proposer_admin` (propose) then `accepter_admin` (accept, signed by the new admin).

## Repository layout

```text
contracts/
  oracle-median/      oracle median contract and its tests
  combo-router/       combo router contract and its tests
  rebalance-guard/    rebalance guard contract and its tests
crates/
  interfaces/         client interfaces of DeFindex, Soroswap, SEP-40 and oracle-median
test-support/
  mocks/              independent test mocks (SEP-40 oracle, Soroswap router and pair, vault, strategy)
  defindex-bench/     runs the deployed DeFindex vault wasm inside the Soroban test environment
tools/
  spec-shaker/        wasm spec post-processing (see "Why spec-shaker exists")
scripts/
  build-wasm.sh       wasm build of the three contracts
  fetch-defindex-wasm.mjs   read-only download of the DeFindex vault wasm for the tests
  ci-local.sh         the CI steps, run locally
```

The code was first written in French. Comments are in English. Identifiers keep their original names so that the contract interfaces match the testnet deployments. A short glossary is at the end of this file.

## Build and test

Requirements: rustup (the pinned toolchain in `rust-toolchain.toml` installs itself on the first cargo call: Rust 1.99.1, target `wasm32v1-none`, clippy and rustfmt) and Node 18 or later for the fetch script.

```bash
# 1. Fetch the DeFindex vault wasm used by the tests (read only, sha256 checked)
node scripts/fetch-defindex-wasm.mjs

# 2. Tests
cargo test --workspace

# 3. Longer property-test run
PROPTEST_CASES=1000 cargo test --workspace

# 4. Wasm build (three contracts, spec post-processing, sha256)
scripts/build-wasm.sh

# 5. Same build with local paths remapped (/cargo, /rustup, /build, /target) and --locked:
#    the hashes do not depend on where the repository or the Cargo home sit
scripts/build-wasm.sh --reproducible

# Everything CI runs, in the same order
scripts/ci-local.sh
```

The wasm files land in `target/wasm32v1-none/release/` (`target/reproducible/wasm32v1-none/release/` with `--reproducible`). Build output is never committed. The default build is the one deployed on testnet; its panic-location strings carry the absolute path of the local Cargo registry. Mainnet builds will use `--reproducible`, which remaps every local path with `--remap-path-prefix`, so the wasm holds no machine-specific path and two checkouts in different folders give the same hashes. Path separators still follow the host OS, so the published hashes will come with the OS and toolchain they were built on.

### What the tests cover

- Unit tests for each contract: nominal paths, every refusal path, authorization trees, two-step admin, pause, rounding and overflow.
- Property tests (proptest) for the invariants checked before the audit: share conservation and rounding in the vault's favor, first-depositor and donation attacks, oracle behavior against an independent 256-bit model, all-or-nothing combo against the real vault, the guard's volume cap and cooldown that splitting cannot bypass and role rights.
- The combo router and the rebalance guard are tested against the **deployed DeFindex vault binary**, not only against a mock. See below.

### Why the DeFindex wasm is fetched and not stored

DeFindex is licensed under GPL-3.0. This repository contains no DeFindex source and no DeFindex binary. The test bench runs the vault wasm that the DeFindex factory deploys on the Stellar testnet (sha256 `f345228dca59c6605789620e9ec62ff4847a0927c33dac7581a955fe746016be`). `scripts/fetch-defindex-wasm.mjs` reads it with one public RPC call, checks the sha256 and saves it under `test-support/defindex-bench/wasm/`, which git ignores. The test `le_wasm_est_celui_du_testnet` checks the hash again.

The Stellar testnet is reset from time to time. If the code entry is gone, set `SOROBAN_RPC_URL` to a network where the same hash is uploaded, or set `DEFINDEX_VAULT_WASM` to a local copy. Tests that use the real vault fail with a clear message when the file is missing.

`crates/interfaces` and `test-support/mocks` reproduce only the public interface of the third-party contracts (type, field and variant names, error codes), as required for the XDR encoding to match. The mocks are independent rewrites of the behavior that matters to these contracts.

### Why spec-shaker exists

`soroban-sdk` 29 refuses to build a contract outside `stellar-cli` unless the build system promises to post-process the contract spec. The SDK leaves markers in the wasm and `stellar-cli` then removes the unused types from the `contractspecv0` section. `scripts/build-wasm.sh` sets the variable that `stellar-cli` would set and runs `tools/spec-shaker`, which does the same post-processing with the `shaking` module of `soroban-spec` 29.0.1, the SDK's own code. It checks that every type referenced by a function is still present and never touches executable code. Byte equality with a `stellar-cli` build has not been verified yet. It is on the audit list.

## Testnet deployment

Label `20261122a`, deployed on November 22, 2026 with throwaway keys. The admin of the three contracts is a throwaway key until it moves to a 2-of-3 multisig.

| Contract | Testnet address |
|---|---|
| oracle-median | `CDCP23KODOFBTB7SKNU6ZDXMZA7CC2LDRVUTLB2BK64QGC65A7WEPHO4` |
| combo-router | `CA5WRDDYY2TXWGZZPTO2HOUBAVEGGUTXMCKEYPHUZYEST7WZLCU2VXLM` |
| rebalance-guard | `CCIF7IN4LTTAAK2B7R6YFUTDC5DPMTYSFRSNA46SABB3XWWPMCBN2KEQ` |
| demo vault A (XLM, USDC; guard as RebalanceManager) | `CD3HTBUR3U6J6RVYULE35AYAPQVTD7743RKUIVDMLNRD2WDIPA3NEZYT` |
| demo vault B (XLM, EURC) | `CAK6Q3MDXWCW7RYFN2JF4LCVOIORLFW2TH6B5OZ7NEAYVFMSMWY6KDPU` |
| demo vault C (USDC, EURC) | `CC6LYMJYY57EGAIQ46Q7QDERA7HCT2JPDPF2ICKYZKJ4TAH42RUHYJRW` |

Example transactions on testnet:

- One combo, 90 test USDC into three vaults in one transaction: `6c0649d0ee2320531fe8a4740a5f4250353260b58352b3c2c84e6e2ed62dec28`.
- One guarded rebalance of vault A: `887589189459e1a1a7067c6f139bdf9f48e456e3e580e25ef804f51e5d724c45`.

Third-party contracts used on testnet: Reflector Pulse CEX feed `CCYOZJCOPG34LLQQ7N24YXBM7LL62R7ONMZ3G6WZAAYPB5OYKOMJRN63`, RedStone SEP-40 `CA7MY6TYNL5Z5H5FYGMN7YWSY3JIZG7LFY3DZ26EEGRBQ2UKTFWHD4ZJ`, Soroswap router `CCJUD55AG6W5HAI5LRVNKAE5WDP5XGZBUDS5WNTIVDU7O264UZZE7BRD`.

The testnet deployment was built from the same code before the comments were translated and the folders renamed. Panic locations and spec documentation sit inside the wasm, so a build of this tree does not reproduce the testnet hashes byte for byte. Behavior is identical: only comments, folder names and crate names changed.

The Stellar testnet will be reset on December 16, 2026. These addresses stop resolving after that date and a new deployment will be listed here.

## Security notes

- Unaudited code. Do not use it on mainnet.
- Until the audit, admin powers are broad: the oracle admin sets the feeds and can upgrade the oracle code, so it can move any price the guard reads. The guard admin can change the operator and the oracle. These roles are meant for an OLTA multisig.
- The guard bounds each swap against the oracle and caps volume to 25% of vault value per 24 hours by default, with one hour between rebalances. The cap works as a bucket that drains continuously, so a 24-hour sliding window can see up to twice the cap.
- Points for auditors are listed in [SECURITY.md](SECURITY.md).

### Responsible disclosure

Please report vulnerabilities privately to **security@olta.finance** <!-- TODO: confirm this mailbox exists before publication --> and do not open a public issue. See [SECURITY.md](SECURITY.md).

## Glossary of identifiers

| Identifier | Meaning |
|---|---|
| `lecture`, `flux`, `set_flux`, `retirer_flux` | reading, feed, set feed, remove feed |
| `parametres`, `en_pause`, `prolonger` | parameters, paused, extend TTL |
| `proposer_admin`, `accepter_admin` | propose admin, accept admin |
| `combo`, `combo_multi`, `autoriser_vault`, `vault_autorise` | combo purchase, multi-token combo, allowlist a vault, vault allowlisted |
| `routeur`, `jambe`, `reliquat`, `parts_min` | router, leg (one asset swap or transfer), leftover, minimum shares |
| `rebalancer`, `apercu`, `operateur`, `glissement_bps` | rebalance, preview, operator, slippage in basis points |
| `set_limites`, `volume_max_bps`, `delai_min_s`, `suivi` | set limits, maximum volume, minimum delay, tracking state |
| `Erreur` | error enum of each contract |

## License

Apache License 2.0, see [LICENSE](LICENSE). The OLTA name is a trademark and is not licensed. The third-party code these contracts call (DeFindex, Soroswap, Reflector, RedStone) keeps its own license and is not part of this repository.

AI coding agents wrote the contracts, the tests and the scripts in this repository under the founder's direction. The contracts pass their own tests and property-based tests. They have had no human code review and no audit yet.
