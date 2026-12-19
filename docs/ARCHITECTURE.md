# OLTA on Stellar: architecture

Version of November 26, 2026. Written by the OLTA Team.

**Status.** Everything described here runs on the Stellar **testnet** only, under throwaway keys, with test tokens that have no value. No OLTA contract has been audited yet. An independent audit is planned before any mainnet use. Public mainnet is planned for 2027.

Conventions used below:

- **Done on testnet**: a transaction or a simulation on the Stellar test network, with its hash.
- **Tested locally**: `cargo test` (Soroban test host) or the app's own test suite.
- **Specified**: written down, not executed.
- **Planned for mainnet**: a step that comes after the audit.

### Read this first

What a reviewer can check, and where:

| Claim | Where to check it | Status |
|---|---|---|
| Three Soroban contracts written in Rust, with 109 tests | this repository: `contracts/`, `cargo test --workspace` (section 6.2) | source and tests are here |
| The contracts work with DeFindex vaults | the tests load the DeFindex vault wasm deployed on testnet; the transactions of section 1.4 buy shares of three DeFindex vaults and rebalance one through the guard | done on testnet |
| Deployed code and settings | addresses and wasm hashes in section 1.3, readable onchain until the testnet reset of December 16, 2026 | done on testnet |
| Deposit gate, `admin-multisig.js`, app | source in private OLTA repositories, not published yet. Only their testnet transactions (section 1.4) are public evidence | described here, not reproducible from this repository |
| Audit, mainnet | nothing yet | planned |

A ten-minute reading path: section 1.1 (what each piece does), section 1.4 (proof transactions), diagrams 3.2 and 3.4 (a purchase, a rebalance) and section 4.3 (known limits). The rest is reference.

---

## 1. Overview

### 1.1 What OLTA builds on Stellar

An OLTA basket is a **DeFindex vault** that holds several Stellar assets. DeFindex does the vault work: deposits, withdrawals, shares and rebalance instructions. OLTA does not fork or modify DeFindex. It adds small Soroban contracts around the vaults and a web app on top.

| Layer | Piece | Who wrote it | Source | Role |
|---|---|---|---|---|
| Vault | DeFindex vault, one per basket | DeFindex (third party) | DeFindex | Holds the assets, mints and burns shares, executes rebalance swaps through its fixed Soroswap router |
| Prices | `oracle-median` | OLTA | this repository | Median of two SEP-40 feeds (Reflector and RedStone). Fail closed |
| Buy path | `combo-router` | OLTA | this repository | One payment, one transaction, shares of several vaults. All or nothing. No OLTA fee |
| Rebalance path | `rebalance-guard` | OLTA | this repository | Holds the vault's RebalanceManager role. Raises every swap minimum to an oracle floor. Caps volume per 24 hours. Enforces a delay between rebalances |
| Deposit path (prototype) | deposit gate (crate `porte-depots`) | OLTA | private, not published yet | An allowlisted deposit path in front of one vault. Withdrawals always open. It does not close the vault: direct deposits stay possible |
| Admin | native Stellar multisig, 2 of 3 | Stellar protocol | Stellar | Intended admin of the OLTA contracts and Manager of the OLTA vaults. Today a throwaway deploy key still holds these roles on the addresses of section 1.3 |
| Admin tooling | `admin-multisig.js` | OLTA | private, not published yet | Prepares, signs and submits one 2-of-3 admin action, each signer on their own machine |
| App | OLTA web app (Next.js) | OLTA | private | Builds the buy transaction, the user's own wallet (Freighter) signs, the server relays |

Design rules that hold across the system:

- **No OLTA fee.** OLTA contracts take nothing. Vaults are created with `vault_fee = 0`. The user pays the network fee and, inside each swap, the Soroswap pool fee that any swap pays. The DeFindex protocol share reads 2,000 bps onchain. It is a share of the vault fee, so it is zero while the vault fee is zero.
- **No OLTA contract keeps funds between transactions**, with one deliberate exception: the deposit gate holds DeFindex shares on behalf of its depositors.
- **No OLTA pause blocks a withdrawal.** Pausing the oracle, the router, the guard or the gate stops new buys, rebalances or gate deposits. Withdrawals stay open.
- **The user signs only what is known at signing time**: one `combo(...)` call and one transfer of the payment token.
- **Admin transfers take two steps** on every OLTA contract (`proposer_admin`, then `accepter_admin` signed by the new admin).
- **Fail closed on prices.** A missing, stale or divergent source gives no price.

Target weights come from OLTA's proprietary engine, offchain. The OLTA Team reviews them. Onchain, the guard does not choose what to trade. It bounds how a rebalance executes.

Testnet vaults hold only freely transferable assets (XLM and the Soroswap test tokens USDC and EURC). Assets with holder restrictions are outside the scope of these contracts: a DeFindex vault is open to any depositor (section 4.3).

### 1.2 Status

| Component | Done on testnet | Tested locally | Specified only | Planned for mainnet |
|---|---|---|---|---|
| `oracle-median` | yes, label `20261122a`; reads XLM, USDC and EURC; refusals seen | 26 tests, incl. a 512-case property test against an independent 256-bit model | | tighter RedStone max age; two fresh feeds per basket asset |
| `combo-router` | yes: 90 test USDC into three vaults in one transaction | 35 tests, incl. all-or-nothing against the deployed DeFindex wasm | | leg cap re-measured with SAC tokens |
| `rebalance-guard` | yes: one guarded rebalance; refusals at the floor, the volume cap and the delay | 31 tests, incl. the volume-splitting property | | settings confirmed after the audit |
| DeFindex demo vaults A, B, C | yes, created and seeded in one transaction each by the DeFindex testnet factory | 17 tests run the deployed vault wasm | | same call, seeded on every asset at target weights |
| 2-of-3 multisig | yes, on a separate throwaway multisig: one signature FAILED onchain, two signatures SUCCESS | the test host does not apply classic account thresholds | | OLTA keys on hardware devices |
| Admin hand-over to the multisig (key session) | rehearsed twice on twin contracts, 19 transactions SUCCESS each time | | the session itself, planned for early December 2026 | same path, with hardware devices |
| `admin-multisig.js` (private) | yes, on throwaway copies: admin actions SUCCESS, one-signature refusal, seven refusals of tampered request files | 36 tests without network | | a separate mainnet tool, to write and review |
| Deposit gate (prototype, private) | yes, on a throwaway copy: allowlist, refusal, pause, withdrawal in pause, share exit in pause | 14 tests against the deployed DeFindex wasm | | use at mainnet not decided (section 5) |
| App buy path (build, sign, submit; private) | combo done on testnet through the build and submit routes on November 22, 2026 (transaction `957756802c1a183ea91d455c79ab7636f5b6bc8a604dd7f17d9108ca72e9f583`, ledger 5861300), signed by a throwaway key of our test tool. The manual test with a real Freighter wallet is pending | wallet adapter, ticket, relay checks | | mainnet routes with the regional check |
| Test token faucet | done on testnet (lab) | limiter, shared store logic | production shared store prepared, not applied | none on mainnet |
| Reproducible build | | two checkouts in two folders give identical bytes | Linux or container build | published hashes with OS and toolchain |
| Audit | | | dossier ready, nothing sent | planned before any mainnet use |

The test counts of the three contracts and the DeFindex bench (26, 35, 31, 17) can be reproduced from this repository. The counts given for the gate and `admin-multisig.js` come from private code and cannot be checked here.

### 1.3 Testnet addresses (label `20261122a`, deployed November 22, 2026)

The admin of the three contracts is a throwaway deploy key until the key session moves it to an OLTA test multisig.

| Contract | Testnet address | Deployed wasm sha256 |
|---|---|---|
| oracle-median | `CDCP23KODOFBTB7SKNU6ZDXMZA7CC2LDRVUTLB2BK64QGC65A7WEPHO4` | `970c2d4a7cec84707d15394ebfc14d6c6fdcb2bb77152fa42aba481ccf0962f4` |
| combo-router | `CA5WRDDYY2TXWGZZPTO2HOUBAVEGGUTXMCKEYPHUZYEST7WZLCU2VXLM` | `c5985074c0f4adc0a761aff9e23a7e077b7da0a5680e6cb2193738a55a53e61b` |
| rebalance-guard | `CCIF7IN4LTTAAK2B7R6YFUTDC5DPMTYSFRSNA46SABB3XWWPMCBN2KEQ` | `c00797f9f127c2388074b99033e5c7c0edeab6d68c3fcb9246c127fd30f14647` |
| demo vault A (XLM, USDC; guard is RebalanceManager) | `CD3HTBUR3U6J6RVYULE35AYAPQVTD7743RKUIVDMLNRD2WDIPA3NEZYT` | DeFindex vault `f345228dca59c6605789620e9ec62ff4847a0927c33dac7581a955fe746016be` |
| demo vault B (XLM, EURC) | `CAK6Q3MDXWCW7RYFN2JF4LCVOIORLFW2TH6B5OZ7NEAYVFMSMWY6KDPU` | same |
| demo vault C (USDC, EURC) | `CC6LYMJYY57EGAIQ46Q7QDERA7HCT2JPDPF2ICKYZKJ4TAH42RUHYJRW` | same |
| deposit gate prototype (throwaway copy, its own throwaway vault) | `CABRCLBX3CQQIIVG4EVMRWTWZ4PCFZRBR2H6OHN6VR3E2C7DV3KNHVNV` | `962cf5814d993bb7307353c61617b85ead13f0e67ac6bb6e2068aa8fe08bc81a` (reproducible build) |

Third-party contracts used on testnet:

| Dependency | Testnet address |
|---|---|
| Reflector Pulse CEX feed (SEP-40, 14 decimals) | `CCYOZJCOPG34LLQQ7N24YXBM7LL62R7ONMZ3G6WZAAYPB5OYKOMJRN63` |
| RedStone SEP-40 feed (8 decimals) | `CA7MY6TYNL5Z5H5FYGMN7YWSY3JIZG7LFY3DZ26EEGRBQ2UKTFWHD4ZJ` |
| Soroswap router | `CCJUD55AG6W5HAI5LRVNKAE5WDP5XGZBUDS5WNTIVDU7O264UZZE7BRD` |
| DeFindex factory | `CDSCWE4GLNBYYTES2OCYDFQA2LLY4RBIAX6ZI32VSUXD7GO6HRPO4A32` |
| XLM (Stellar asset contract) | `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC` |
| Test USDC (Soroswap test token, plain Soroban token) | `CB3TLW74NBIOT3BUWOZ3TUM6RFDF6A4GVIRUQRQZABG5KPOUL4JJOV2F` |
| Test EURC (Soroswap test token, plain Soroban token) | `CBQDUWBOHS7P4TZIJ3KUPUZQOWMKJC6CQPPFEONSV3BH4X27YVEXWNOT` |

Read again on November 26, 2026 with read-only RPC calls: the wasm hashes above, the admin, the oracle feeds and parameters, the guard settings, the router allowlist (vaults A, B, C) and the roles of the three demo vaults match this section. On the demo vaults the deploy key is Manager, EmergencyManager and fee receiver. The guard is RebalanceManager of vault A only. The gate copy is left paused.

The Stellar testnet is reset on December 16, 2026. These addresses stop resolving after that date. A new deployment will be listed in the [README](../README.md).

### 1.4 Proof transactions

| Date | What | Transaction hash | Result |
|---|---|---|---|
| November 22, 2026 | Contract-level combo, run by the deployment script: 90 test USDC into vaults A, B and C | `6c0649d0ee2320531fe8a4740a5f4250353260b58352b3c2c84e6e2ed62dec28` | SUCCESS. 90 USDC debited exactly. Router balances zero afterwards |
| November 22, 2026 | One guarded rebalance of vault A (2.5 USDC to XLM) | `887589189459e1a1a7067c6f139bdf9f48e456e3e580e25ef804f51e5d724c45` | SUCCESS. 143 bps of the volume bucket used |
| November 22, 2026 | Guard refusals | simulations | below the oracle floor: vault error 201. Over the volume cap: guard error 12. Within the delay: guard error 13 |
| November 21, 2026 | 2-of-3 threshold on a separate throwaway multisig, one signature | `c4dc261f581cd441a980960e059c9f4a5473b8fa91081598688e8e1552c48620` | FAILED onchain: signature weight is lower than threshold |
| November 21, 2026 | 2-of-3 threshold on the same multisig, two signatures | `84b7b691766bfa83e6fdba3f14cc9fc1c8c871580f0d4e5a4f75607505fc13e5` | SUCCESS |
| November 23, 2026 | Gate on a throwaway copy: allowlisted deposit | `d465131580de4b17fc951a8847c8a5282955afcb9a4eed6e477ce2a9ea118e5b` | SUCCESS. Shares held by the gate |
| November 23, 2026 | Gate on a throwaway copy: third party deposits directly into the vault | `bad15a9ffb75a2fd15f49438b151f78f818b4e0b6e63ff33b0e911e71629bad1` | SUCCESS. The gate does not close the vault (known limit) |
| November 23, 2026 | Gate on a throwaway copy: withdrawal while paused | `1bec95d2b96ee918ab49213b74696afcb847f573cf1f67216b4e6bcfa08b17cc` | SUCCESS |
| November 23, 2026 | Gate on a throwaway copy: share exit while paused | `d7746d0cdf69ca35491517a2ac60855141b703dc2760953ab3b3d7a86e90d433` | SUCCESS. DeFindex shares handed to the depositor |

---

## 2. Components

### 2.1 oracle-median

**Responsibility.** For one token, read two SEP-40 feeds, scale both to the same decimals, refuse anything doubtful and return the median with the older timestamp. With two sources the median is the mean of the two prices. Source: [`contracts/oracle-median/src/lib.rs`](../contracts/oracle-median/src/lib.rs).

**Interface.**

| Function | Who | Effect |
|---|---|---|
| `price(asset) -> (i128, u64)` | anyone | median price and the older of the two timestamps |
| `lecture(asset) -> Lecture` | anyone | same computation with both source prices and timestamps |
| `decimals()`, `admin()`, `parametres()`, `flux(asset)`, `en_pause()` | anyone | views |
| `prolonger(actifs)` | anyone, no auth | extends instance, code and the listed feed entries to 30 days |
| `set_flux(asset, flux)`, `retirer_flux(asset)` | admin | set or remove the feeds of a token |
| `set_parametres(p)` | admin | max ages (up to 7 days), divergence bound (1 to 5,000 bps), output decimals (up to 18) |
| `set_pause(bool)` | admin | while paused, every read fails |
| `proposer_admin(new)`, `accepter_admin()` | admin, then the new admin | two-step admin transfer |
| `upgrade(wasm_hash)` | admin | replaces the code, address unchanged, immediate |

**Checks on every read.** Reflector is always required. The second source is `Flux(RedStone feed)` or `Aucune` (none) by explicit admin choice. A source call that fails, returns no price, returns a non-positive price or carries an older timestamp than its max age is refused with a named error. A timestamp more than 30 s in the future is refused. Decimals are read from each source on every call. If the two prices differ by more than `ecart_max_bps` of the smaller one, the read fails.

**Feeds configured on testnet (`20261122a`).**

| Token | Reflector key | RedStone key | Mode |
|---|---|---|---|
| XLM (`CDLZFC3S…CYSC`) | `Other(XLM)` | `Stellar(CDLZFC3S…CYSC)` | median of two |
| test USDC (`CB3TLW74…OV2F`) | `Other(USDC)` | `Stellar(CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA)` (a testnet USDC asset contract that RedStone quotes: the Soroswap test token has no feed of its own, so it is matched by symbol) | median of two |
| test EURC (`CBQDUWBO…WNOT`) | `Other(EURC)` | none (RedStone has no EURC feed on testnet) | single source, explicit choice |

**Parameters on testnet.** Reflector max age 900 s (Reflector publishes every 300 s). RedStone max age 46,800 s (fits the 12-hour testnet heartbeat; far too wide for mainnet). Divergence bound 200 bps. Output decimals 14.

**Hold versus fallback.** Onchain the oracle holds: a missing or stale source gives no price. The guard then refuses the rebalance. There is no automatic fallback to one source. Single-source mode exists only as a per-asset configuration written by the admin (`set_flux` with no second source). It is the emergency lever when one provider stops. The combo router does not read the oracle, so an oracle outage stops rebalances, not buys or withdrawals.

**Admin powers.** The admin chooses the feeds and the code. It can therefore make the oracle return any price. This is why the admin is meant to be the multisig. The timelock question is on the audit list. The contract holds no funds. Events: `FluxModifie`, `FluxRetire`, `ParametresModifies`, `PauseModifiee`, `AdminPropose`, `AdminChange`, `CodeMisAJour`.

**Storage and TTL.** Instance: `Admin`, `AdminPropose`, `Parametres`, `Pause`. Persistent: `Flux(asset)`. Reads never extend a TTL, so a reader never pays rent. Admin calls extend the instance to 30 days when it is under 7 days. `prolonger` is public.

### 2.2 combo-router

**Responsibility.** In one invocation the user pays with one token. The router swaps it on Soroswap into the assets of each selected vault, deposits into each vault and hands the shares to the user. Any failing check reverts the whole transaction. No OLTA fee. Source: [`contracts/combo-router/src/lib.rs`](../contracts/combo-router/src/lib.rs).

**Interface.**

| Function | Who | Effect |
|---|---|---|
| `combo(utilisateur, jeton_paiement, montant_total, ordres, echeance)` | user (signs) | the default path, one payment token |
| `combo_multi(utilisateur, paiements, ordres, echeance)` | user (signs) | variant with up to 3 payment tokens, same engine |
| `admin()`, `routeur()`, `en_pause()`, `vault_autorise(vault)` | anyone | views |
| `prolonger(vaults)` | anyone, no auth | extends instance, code and the listed allowlist entries |
| `autoriser_vault(vault, bool)` | admin | allowlist of vaults the router may buy |
| `set_pause(bool)` | admin | stops `combo` and `combo_multi` |
| `proposer_admin(new)`, `accepter_admin()` | admin, then the new admin | two-step admin transfer |

Each order names a vault, its share of the payment, one `SwapActif` per vault asset (path, amount in, `sortie_min`, `reliquat_max_au_vault`) and `parts_min`.

**Authorization.** The user authorizes one invocation tree: `combo(...)` with every argument and, under it, one `transfer(user, router, total)`. In the app flow the user is the transaction source, so their single envelope signature covers this tree. The router deposits in its own name (`from = router`). It computes the exact amounts the vault will pull, the same way DeFindex does. It then pre-authorizes those transfers itself (`authorize_as_current_contract`), each one right before the call it serves. Swaps send their output to the router (`to = router`). Reason: the vault pulls amounts that depend on swap results, so a user signature on those amounts would break at the slightest price move.

**Bounds.**

| Bound | Value | Why |
|---|---|---|
| vaults per call | 5 (the app uses at most 3) | |
| assets per vault | 8 | |
| legs per call (`MAX_JAMBES`) | 15 (one leg per vault asset, one more per hop past the first); error 22 above | measured on testnet: memory (40 MiB per transaction) binds before instructions; 17 legs pass, 18 exceed |
| path length | 4 (3 hops) | |
| deadline | must be in the future and at most 1 hour ahead | a signed intent must not linger |
| `sortie_min` | must be positive on a real swap | |
| `parts_min` | must be positive | first line against share-price inflation |

**Leftovers.** A swap rarely matches the vault's ratio exactly. A leftover at or below the user-signed `reliquat_max_au_vault` stays in the vault (it benefits holders, no shares are minted). Above it, the leftover goes back to the user. Reason: on mainnet a classic asset refuses a transfer to an account without a trustline, so returning a few units of dust could make the whole buy fail. The app sets this threshold to dust and checks trustlines before the buy.

**All or nothing.** Shares and swap outputs are measured by balance difference. A final check requires every touched balance of the router to return to its starting value (error 16 otherwise). Re-entry is refused by the host (tested).

**Admin powers.** Allowlist, pause and admin transfer. No `upgrade`. The Soroswap router is fixed in the constructor. The admin cannot move user funds.

**Storage and TTL.** Instance: `Admin`, `AdminPropose`, `Routeur`, `Pause`. Persistent: `VaultAutorise(vault)`. `combo` extends nothing. Events: `ComboExecute` (per vault: shares, deposited amounts, leftovers, part left to the vault), `VaultAutorisation`, `PauseModifiee`, `AdminChange`. In the router and the guard `proposer_admin` publishes no event. Only the acceptance does.

### 2.3 rebalance-guard

**Responsibility.** Hold the RebalanceManager role of OLTA vaults and forward rebalance instructions only inside price and volume bounds. Source: [`contracts/rebalance-guard/src/lib.rs`](../contracts/rebalance-guard/src/lib.rs).

**Interface.**

| Function | Who | Effect |
|---|---|---|
| `rebalancer(vault, instructions)` | operator key | guarded rebalance; returns the instructions sent to the vault |
| `apercu(instructions)` | anyone | dry run of the guard transform |
| `volume_disponible_bps(vault)`, `suivi(vault)` | anyone | volume left in the bucket, bucket state |
| `admin()`, `operateur()`, `oracle()`, `glissement_bps()`, `volume_max_bps()`, `delai_min_s()`, `en_pause()` | anyone | views |
| `prolonger()` | anyone, no auth | extends instance and code |
| `set_operateur`, `set_oracle`, `set_glissement` (1 to 1,000 bps), `set_limites` (volume 1 to 10,000 bps per 24 h, delay 0 to 7 days), `set_pause` | admin | settings |
| `proposer_admin(new)`, `accepter_admin()` | admin, then the new admin | two-step admin transfer |

**What it checks.** At most 10 instructions. For each swap, the expected output from the oracle median, minus the allowed slippage, becomes the floor: the guard raises the minimum of a `SwapExactIn` or lowers the maximum input of a `SwapExactOut`. Arithmetic is 256-bit. Then the volume bucket: the oracle value of the swaps, in bps of the vault's oracle value, is added to a bucket that drains continuously over 24 hours. Above the cap the call fails (error 12). A minimum delay separates two rebalances of the same vault (error 13). Swap value is rounded up and vault value rounded down, so splitting a swap never reduces the counted volume. `Unwind` and `Invest` pass unpriced and count no volume (no strategy is used).

**Settings on testnet.** Slippage 100 bps. Volume cap 2,500 bps per 24 h. Delay 3,600 s. With these settings a stolen operator key can lose at most about 0.25% of vault value per day on average. Over any sliding 24-hour window the bound is 0.5%.

**RebalanceManager role.** DeFindex accepts a contract as RebalanceManager. When the guard calls the vault directly, its `require_auth` is satisfied without any human signature. Known limit: DeFindex `rebalance` also accepts the Manager, so the Manager can rebalance without the guard. The Manager role therefore sits with the multisig and is reserved for role changes.

**Admin powers.** The admin can name itself operator or plug in another oracle, then rebalance within DeFindex limits. It cannot send a vault asset to an arbitrary address: DeFindex only swaps between vault assets and back into the vault. No `upgrade`.

**Storage and TTL.** Instance: `Admin`, `AdminPropose`, `Operateur`, `Oracle`, `GlissementBps`, `Pause`, `VolumeMaxBps`, `DelaiMinS`. Temporary: `Suivi(vault)` (the bucket), with a TTL sized to outlive the 24-hour window. If it expires the bucket resets to empty. The operator path extends no TTL.

### 2.4 Deposit gate (prototype)

**Responsibility.** A DeFindex vault has no depositor allowlist, no deposit pause and no cap. The gate is an OLTA contract that becomes the only depositor OLTA itself uses. One gate per vault, fixed in the constructor.

**Source.** Private OLTA repository, not published yet. Nothing in this section can be reproduced from this repository. The public evidence is the set of gate transactions in section 1.4 and the deployed wasm hash in section 1.3.

**Interface.**

| Function | Who | Effect |
|---|---|---|
| `deposer(deposant, voulus, minimums, parts_min)` | allowlisted depositor (signs) | requires allowlist, no pause, `parts_min > 0`. The gate deposits with `from = gate`, keeps the DeFindex shares, credits internal shares one for one and returns the leftover |
| `retirer(deposant, parts, minimums_sortie)` | depositor | **always open**, even paused, even after removal from the allowlist. Assets in kind |
| `sortir_parts(deposant, parts)` | depositor | **always open**. The depositor takes the DeFindex shares themselves and holds them directly. This is the exit when an asset can no longer be paid to them (trustline removed, issuer freeze) |
| `parts(deposant)`, `total_parts()`, `est_autorise(deposant)`, `en_pause()`, `vault()`, `admin()` | anyone | views |
| `prolonger(adresses)` | anyone, no auth | extends instance and the listed entries |
| `autoriser(deposant, bool)`, `set_pause(bool)` | admin | allowlist and deposit pause |
| `proposer_admin(new)`, `accepter_admin()` | admin, then the new admin | two-step admin transfer |

**Authorization.** Same pattern as the router. The depositor signs `deposer(...)` and, under it, the transfers of the amounts they chose. The gate computes what DeFindex will pull, pre-authorizes exactly that, deposits and measures the shares it received by balance difference.

**Admin powers.** Allowlist, deposit pause and admin transfer. **No admin path to the shares or the assets.** No `upgrade`: a bug is handled by a new gate. Internal shares are not transferable.

**Known limit.** The gate closes only the OLTA path. The vault stays open: anyone can still call `deposit` directly on the DeFindex vault. This was proven on testnet (section 1.4). A direct depositor is not diluted and has no power over OLTA's position. OLTA has no power over theirs.

**Storage and TTL.** Instance: `Admin`, `AdminPropose`, `Vault`, `Pause`, `TotalParts`. Persistent: `Autorise(address)`, `Parts(address)`. Unlike the router and the guard, the gate extends its instance on every deposit, withdrawal, share exit and admin call. It also extends the entries it writes. Events: `Depot`, `Retrait`, `PartsSorties`, `Autorisation`, `PauseModifiee`, `AdminPropose`, `AdminChange`.

### 2.5 DeFindex vault roles

OLTA vaults are created through the DeFindex factory with `upgradable = false`, `vault_fee = 0` and no strategy.

| Role | Holder on OLTA vaults | Can | Cannot |
|---|---|---|---|
| Manager | OLTA multisig | `rebalance` with any minimum (bypasses the guard); `rescue`; pause and unpause strategies; name every role; `lock_fees` with a new vault fee | send an asset to an arbitrary address; add an asset, strategy or router; mint shares; block a withdrawal; upgrade the vault (`upgradable = false`) |
| EmergencyManager | OLTA multisig | `rescue`, pause and unpause strategies | rebalance, swap, change roles or fees |
| RebalanceManager | `rebalance-guard` | `rebalance` | everything else |
| VaultFeeReceiver | OLTA multisig | receive the vault share of locked fees (zero with `vault_fee = 0`) | |
| Depositor | anyone | `deposit`, `withdraw` in kind, pro rata | choose the asset received |

`set_manager` takes one step and is signed by the current Manager only. On testnet today the demo vaults A, B, C have the deploy key as Manager. The key session creates new OLTA vaults with the multisig in these roles.

### 2.6 The 2-of-3 multisig and `admin-multisig.js`

**The multisig.** A classic Stellar account. Three signers of weight 1. Master key weight 0. Thresholds 2/2/2. Soroban checks a classic account's signatures against its medium threshold, so every admin call needs two signatures. It is the admin of the OLTA contracts and the Manager, EmergencyManager and FeeReceiver of the OLTA vaults.

**The tool.** `admin-multisig.js` signs one admin action without ever bringing the keys together. It is a Node script in a private OLTA repository, not published yet. It has been used on throwaway copies only. The contracts of section 1.3 have not been handed to a multisig yet.

| Step | Who | What happens | Key read |
|---|---|---|---|
| `prepare` | preparer | builds the call, simulates it, writes a request file: auth entry, unsigned envelope, summary "before, after", 8-character fingerprint | none |
| `sign` | each signer, on their own machine | rebuilds the summary from the signed entry and the closed catalog, never from the file's text: method, target, threshold, argument count and types. Re-reads "before" onchain, recomputes "after" and the expiry from the ledger, re-reads the role holder. The signer compares the fingerprint aloud. Adds one signature | their own, from a local file or masked input |
| `submit` | preparer or signer | same re-reading, then checks signatures on Horizon (weight at least the threshold), refuses if the state moved since `prepare`, re-simulates in enforce mode, sends, reads back, writes a proof | the payer's (fees only, no power) |
| `fusionner` | anyone | merges the signatures of two copies of the same request | none |

**Catalog.** Oracle (`set_flux`, `retirer_flux`, `set_parametres`, `set_pause`, `upgrade`, admin transfer). Guard (`set_operateur`, `set_oracle`, `set_glissement`, `set_limites`, `set_pause`, admin transfer). Router (`autoriser_vault`, `set_pause`, admin transfer). Gate (`autoriser`, `set_pause`, admin transfer). DeFindex vault (`set_manager`, `set_emergency_manager`, `set_rebalance_manager`, `set_fee_receiver`, `pause_strategy`, `unpause_strategy`, `rescue`). Signer rotation (`setOptions`, high threshold). `prolonger` is not in it: it is public.

**Refusals.**

- An entry that does not match its catalog action is refused at `sign` and at `submit`. So is an entry that authorizes sub-calls.
- A rotation is read in full: exactly two `setOptions` operations, signer fields only, empty memo, fees at most 1,000 stroops per operation.
- Validity is capped at 168 hours.
- An entry authored by another account than the anchored multisig is refused.
- Exit codes: 0 done; 2 refused before sending; 3 not enough signatures or read-back mismatch; 4 input interrupted; 5 outside testnet without a matching `--multisig`; 1 error.

**Network rule.** The tool works on testnet only. The network passphrase is read in the configuration, the request, the RPC and Horizon. Outside testnet, `--multisig` is mandatory (code 5), before any key or file is read. Even with it, the mainnet passphrase is refused (code 2). A mainnet tool will be a separate file, written, reviewed and rehearsed with hardware devices. On testnet, a missing anchor only prints a warning.

**Limits.** Once a file carries two signatures, anyone who holds it can execute the action until it expires: a Soroban authorization is bound neither to the payer nor to the tool. The "state moved" refusal is a tool check, not a chain rule. `sign` in offline mode cannot re-read the chain and marks what it could not verify. Hardware signing is not built.

### 2.7 The app

**Stack.** Next.js. The Stellar pieces sit in server routes and in client modules that load nothing until used. The app source is private and is not in this repository. This section describes the app release of November 26, 2026. None of it can be reproduced from this repository.

- **Feature flags, off by default.** Every testnet route answers 404 unless its server flag is on. In production a second public flag, fixed at build time, is also required.
- **Wallet.** Freighter, loaded only on the "Connect wallet" tap. Before any signing request the app checks that the wallet is on the testnet passphrase and on the same account. A lab signer exists for development and is never allowed in production.
- **Build.** The server reads each vault's holdings, quotes each swap, sets `sortie_min` and the leftover threshold, checks the user can receive every vault asset, simulates, sets `parts_min` from the simulation and gives back an unsigned envelope. The wallet signs it once. No server key is involved.
- **Build ticket.** With the envelope the server gives a ticket (transaction hash, expiry, HMAC). At submit time any change by the wallet is refused, exactly one signature by the source is required and only a single `combo` call to OLTA's router, for the signer's own account, is relayed.
- **Regional check** (the Country guard of the diagrams). Before it builds or relays an order, the server checks the visitor's region from the hosting platform's header and refuses orders where they are not offered.
- **Faucet, testnet only.** "Get test tokens" pays a fixed amount of test USDC per claim, with limits per address, per IP and per network and a daily budget. There is no faucet on mainnet.

---

## 3. Diagrams

### 3.1 Components

```mermaid
flowchart LR
  subgraph browser["Browser"]
    UI["OLTA web app"]
    FW["Freighter wallet"]
  end
  subgraph server["OLTA app server"]
    GEO["Country guard"]
    BUILD["Build route: quote, simulate, ticket"]
    SUBMIT["Submit route: ticket check, relay"]
    FAUCET["Faucet, testnet only"]
  end
  subgraph chain["Stellar, Soroban"]
    COMBO["combo-router"]
    GATE["deposit gate, prototype"]
    GUARD["rebalance-guard"]
    ORACLE["oracle-median"]
    VAULT["DeFindex vaults, one per basket"]
    SWAP["Soroswap router and pairs"]
    REF["Reflector SEP-40"]
    RED["RedStone SEP-40"]
  end
  MS["OLTA multisig, 2 of 3"]
  OP["Operator key"]
  DEP["Allowlisted depositor"]

  UI -->|connect, sign| FW
  UI -->|build, submit| GEO
  GEO --> BUILD
  GEO --> SUBMIT
  UI -->|claim| FAUCET
  BUILD -.->|read, quote, simulate| COMBO
  SUBMIT -->|signed transaction| COMBO
  COMBO -->|swaps| SWAP
  COMBO -->|deposit, from router| VAULT
  DEP -->|deposer, retirer, sortir_parts| GATE
  GATE -->|deposit, withdraw, from gate| VAULT
  OP -->|rebalancer| GUARD
  GUARD -->|price| ORACLE
  ORACLE --> REF
  ORACLE --> RED
  GUARD -->|rebalance as RebalanceManager| VAULT
  VAULT -->|rebalance swaps| SWAP
  MS -.->|admin| COMBO
  MS -.->|admin| GUARD
  MS -.->|admin| ORACLE
  MS -.->|admin| GATE
  MS -.->|Manager, EmergencyManager| VAULT
```

### 3.2 A purchase

```mermaid
sequenceDiagram
  autonumber
  actor U as User in the OLTA app
  participant W as Freighter
  participant A as App server
  participant R as Stellar RPC
  participant C as combo-router
  participant S as Soroswap
  participant V as DeFindex vaults
  U->>A: build (address, amount, vaults)
  A->>A: feature flag, rate limit, country guard
  A->>R: read vault holdings, quote each swap
  A->>R: simulate combo with parts_min = 1
  A->>R: simulate again with parts_min and minimums
  A-->>U: unsigned envelope and build ticket
  U->>W: read network and account
  W-->>U: the app stops unless testnet and the same account
  U->>W: sign the envelope
  W-->>U: envelope signed once by the user, the transaction source
  U->>A: submit (signed envelope, ticket)
  A->>A: country guard, ticket and hash check, one signature, one combo call only
  A->>R: send the transaction unchanged, no server key
  R->>C: combo(user, pay token, total, orders, deadline)
  C->>C: user auth, checks, transfer of the total to the router
  loop each vault
    loop each vault asset
      C->>S: swap_exact_tokens_for_tokens with signed sortie_min
      S-->>C: asset, measured by balance difference
    end
    C->>V: deposit exact amounts, from router
    V-->>C: shares
    C-->>U: shares, at least the signed parts_min
    C-->>U: each leftover above its signed threshold
    C->>V: each leftover at or below its signed threshold
  end
  C->>C: every router balance back to its starting value
  Note over C,V: any failed check reverts the whole transaction
  A-->>U: hash and shares per vault, read from the ComboExecute event
```

### 3.3 An admin action, 2 of 3

```mermaid
sequenceDiagram
  autonumber
  participant P as Preparer
  participant T as admin-multisig.js
  participant SA as Signer A machine
  participant SB as Signer B machine
  participant N as Stellar testnet
  P->>T: prepare(action, arguments, multisig anchor, payer)
  T->>N: simulate the call, read the state before
  T-->>P: request file with auth entry, unsigned envelope, summary, fingerprint
  P->>SA: request file, no secret inside
  SA->>T: sign(request, multisig anchor, key A)
  T->>N: re-read state, role holder, expiry
  T-->>SA: summary rebuilt from the entry and the catalog, fingerprint
  SA->>SB: request file with one signature
  SB->>T: sign(request, multisig anchor, key B)
  T-->>SB: weight 2 of 2, ready
  SB->>T: submit(request, multisig anchor, payer key)
  T->>N: check signers on Horizon, re-simulate in enforce mode
  T->>N: send transaction, payer pays the fee
  N-->>T: SUCCESS
  T-->>SB: state read back, proof file
  Note over T,N: one signature only gives code 3 and nothing is sent
```

### 3.4 A rebalance through the guard

```mermaid
sequenceDiagram
  autonumber
  participant O as Operator key
  participant G as rebalance-guard
  participant M as oracle-median
  participant F as Reflector and RedStone
  participant V as DeFindex vault
  participant S as Soroswap
  O->>G: rebalancer(vault, instructions)
  G->>G: operator auth, pause, at most 10 instructions
  loop each swap instruction
    G->>M: price(asset in), price(asset out)
    M->>F: lastprice and decimals
    F-->>M: price and timestamp
    M-->>G: median or an error (fail closed)
    G->>G: set the floor at oracle value minus slippage
  end
  G->>G: delay since the last rebalance
  G->>V: fetch_total_managed_funds
  G->>G: add the swap value to the volume bucket
  G->>V: rebalance(caller guard, guarded instructions)
  V->>S: swaps through the vault's fixed router
  S-->>V: output back to the vault
  Note over G,V: below the floor, over the cap or within the delay the whole transaction fails
```

### 3.5 A deposit through the gate

```mermaid
sequenceDiagram
  autonumber
  actor D as Allowlisted depositor
  participant P as deposit gate
  participant V as DeFindex vault
  actor X as Third party
  D->>P: deposer(depositor, wanted, minimums, parts_min)
  P->>P: depositor auth, pause check, allowlist check
  D->>P: transfer of the wanted amounts, signed with the call
  P->>V: get_assets, fetch_total_managed_funds, total_supply
  P->>P: compute the exact amounts DeFindex will pull
  P->>V: deposit(amounts, minimums, from gate)
  V-->>P: DeFindex shares, held by the gate
  P->>P: credit internal shares one for one
  P-->>D: leftover returned
  D->>P: retirer(depositor, shares, minimums), always open
  P->>V: withdraw(shares, minimums, from gate)
  V-->>P: assets in kind
  P-->>D: assets
  D->>P: sortir_parts(depositor, shares), always open
  P-->>D: DeFindex shares
  X->>P: deposer(third party, ...)
  P-->>X: refused, error 1, not allowlisted
  X->>V: deposit directly
  V-->>X: shares, the gate does not close the vault
```

---

## 4. Invariants, threat model, known limits

### 4.1 Invariants (property-tested)

Method: `proptest` 1.12.0. The router and the guard run against the **deployed DeFindex vault wasm** (`f345228d…16be`) loaded in the test host, with real token contracts of the test environment, Soroswap mocks at fixed rates and a strategy mock. Rights tests authorize only the expected address. The authorizations OLTA contracts give themselves are never mocked. Independent models: a 256-bit reference for the oracle (multiply then divide, while the contract divides first in i128) and a rewritten DeFindex deposit model compared with the real vault.

| # | Property | Verdict |
|---|---|---|
| 1 | Share conservation: sum of balances equals total supply over random deposits, withdrawals, gains, donations and investments by three users; the amount of vault assets behind one share never decreases through these operations (a statement about accounting and rounding only); nobody withdraws more than deposits plus their share of gains, up to one unit of rounding per operation | holds (real wasm) |
| 2 | Rounding always favors the vault; no loop of small deposits and withdrawals extracts value; a zero-share deposit is refused without debit | holds (real wasm) |
| 3 | First depositor and donation inflation never profit the attacker | holds, with two DeFindex limits (4.3) |
| 4 | Oracle: stale sources, divergence beyond the bound, missing source, extreme prices, decimals, future timestamps give the same price or the same error as the model, never a panic | holds (512 cases) |
| 5 | Pause and emergency: withdrawal possible while a strategy is paused and invested; `rescue` only by EmergencyManager or Manager; OLTA pauses never block a withdrawal | holds, with one DeFindex limit (failed strategy) |
| 6 | Role rights: only the role address passes `require_auth`; the guard holds its role without a human signature; the 2-of-3 threshold holds on the network | holds; the threshold is proven on testnet because the test host does not apply classic account thresholds |
| 7 | Router all or nothing: success if and only if no failure condition; on failure no balance moves; nothing stays in the router; router amounts equal the real vault's | holds (real wasm); fails without loss with unlocked strategy gains and a non-zero vault fee |
| 8 | Guard: the 24-hour volume cap and the delay cannot be bypassed by splitting or spreading | was broken, fixed on November 22, 2026 (swap value now rounded up), then redeployed as `20261122a` |

The gate adds its own tests against the real wasm: seed through the gate, refusal outside the allowlist, pause without blocking withdrawal, exact depositor authorizations, issuer freeze (`retirer` fails, `sortir_parts` passes), lifetime after 25 days, donations to the gate.

### 4.2 Threat model

**Assets at risk.** Vault assets. The user's payment tokens during one `combo` call. The price per share, which depends on rebalance swaps. Oracle integrity. Availability of the buy and rebalance paths. Control of the admin and Manager roles. Positions held through the gate.

**Actors.**

| Actor | Trust | Notes |
|---|---|---|
| User | untrusted | signs only `combo(...)` and one transfer |
| OLTA multisig | trusted, 2 of 3 | can rebalance without bounds through the Manager role and can control oracle prices. On testnet the three keys are held by one person on one machine |
| Operator key | semi-trusted, single key, assumed compromisable | bounded by the guard |
| Oracle operators | trusted individually up to the divergence bound | two independent sources |
| Front-runner | untrusted | bounded by signed minimums and the oracle floor |
| Preparing machine of admin requests | untrusted for content | bounded by the catalog, the anchor and the fingerprint read aloud |
| App server | trusted for availability, never for funds | holds no user key; holds the ticket secret and, on testnet, the faucet distributor key |
| Anyone | untrusted | may donate to a vault, deposit or withdraw directly, call `prolonger`, create DeFindex vaults naming any address in any role |
| DeFindex, Soroswap, Reflector and RedStone contracts | third-party code, trusted as deployed | not written, audited or rebuilt by OLTA. OLTA vaults are created with `upgradable = false` |

**Attack surfaces.**

| # | Surface | Mitigation | Residual risk |
|---|---|---|---|
| T1 | One oracle source wrong | median of two; refuse beyond 200 bps; non-positive refused; decimals re-read | a wrong source moves the result by at most half the band (about 1%); both wrong in the same direction within the band go undetected; EURC is single-source on testnet |
| T2 | Stale feed | per-source max age; future timestamp beyond 30 s refused; fail closed | RedStone max age is set for the testnet heartbeat; it must be tightened for mainnet |
| T3 | Oracle admin | admin is the multisig; events for monitoring | no timelock on `set_flux` or `upgrade` (audit question) |
| T4 | Router authorization tree | user signs every argument and one transfer; the router pre-authorizes exact amounts right before each call | ordering of pre-authorizations is a review point; a mismatch fails without loss |
| T5 | Leftovers and trustlines | signed dust threshold; final balance check | the app must check trustlines and set the threshold in value |
| T6 | Faulty or malicious allowlisted vault | balance-difference measurement, `parts_min > 0`, exact pre-authorizations, host re-entry ban, final check; allowlist is admin-only | such a vault can still make a buy fail or mint less, bounded by `parts_min` |
| T7 | Sandwich on buy swaps | signed `sortie_min` per leg, `parts_min` per vault, deadline at most 1 h | value up to the slack in the minimums |
| T8 | Stolen operator key | oracle floor per swap; volume bucket; delay; splitting never reduces volume | about 0.25% of vault value per day on average at default settings; the Manager can bypass the guard (a DeFindex rule) |
| T9 | Guard pointed at a fake vault | the fake vault cannot call a real vault in the guard's name; buckets keyed by vault | none known |
| T10 | First depositor and donation | DeFindex locks 1,000 shares on the first deposit; OLTA seeds every vault; buys require `parts_min > 0` | a direct DeFindex `deposit` has no share minimum |
| T11 | Pause abuse | pauses stop buys, rebalances, gate deposits and oracle reads only | the admin can stop buys and rebalances |
| T12 | Upgrade abuse | only the oracle is upgradable; router, guard and gate are not; vaults are not | see T3 |
| T13 | Resource limits | caps on vaults, assets, legs, path, payment tokens, instructions | a too-heavy call fails at simulation, without loss |
| T14 | Rent | no TTL extension on user or operator paths of the router, guard and oracle; public `prolonger` | an archived entry must be restored by the next caller |
| T15 | Admin hand-over | two-step on OLTA contracts | DeFindex `set_manager` is one step |
| T16 | Third-party direct deposit into an OLTA vault | none onchain: a DeFindex vault has no depositor allowlist. The gate and the router allowlist only bound OLTA's own paths. A direct depositor is not diluted and gains no power over other holders. Monitoring of other holders is planned | the vault stays open to direct deposits; see 4.3 |
| T17 | Bug in the gate | withdrawal and share exit always open; no admin path to shares; one gate per vault | a gate bug would touch every position held through that gate; no upgrade |
| T18 | Tampered admin request file | catalog check, summary rebuilt from the entry, anchored multisig, fingerprint, sub-calls refused, rotation read in full | a fully signed file is executable by anyone until it expires (168 h at most) |
| T19 | Envelope changed between build and submit | build ticket, hash recomputed on the testnet passphrase, one signature by the source, single `combo` call only | the ticket secret must stay secret and shared across instances |
| T20 | Order from a region where it is not offered | server check on build and submit. Header set by the hosting platform | without a region header the order passes today |
| T21 | Faucet drain (testnet) | per address, per IP, per network, burst and daily limits; clamped in production; shared store required in production | test tokens only; switching off is a human decision on abuse signs |

### 4.3 Known limits

- Nothing is audited. Every key in use is a testnet key. On the addresses of section 1.3 a single throwaway key is still admin of the three contracts and Manager of the demo vaults.
- The oracle is upgradable by its admin, at once and without a timelock. Whoever controls the admin controls the prices the guard uses.
- The Manager of a vault can set a non-zero vault fee with `lock_fees`. OLTA vaults start at zero and the Manager role is meant for the multisig.
- The DeFindex Manager can call `rebalance` with any minimum. The guard protects the routine path only. The Manager is the multisig and is reserved for role changes.
- DeFindex `set_manager` is one step, immediate.
- A DeFindex vault has no depositor allowlist, no deposit pause and no cap. Neither the router nor the gate closes the vault itself. Anyone can deposit directly at any time.
- A direct DeFindex `deposit` has no share minimum. Right after a price-per-share inflation a direct depositor can lose value. OLTA paths always sign `parts_min`.
- The first deposit fixes the basket composition. Mainnet vaults will be created and seeded in one transaction, on every asset at target weights.
- A failed strategy blocks withdrawals that need to unwind it. OLTA vaults use no strategy.
- With unlocked strategy gains and a non-zero vault fee, the router's exact pre-authorization mismatches and the buy fails, without loss. OLTA vaults use `vault_fee = 0`.
- The guard's bucket drains continuously: up to twice the cap on a sliding 24-hour window.
- The leg cap was measured with wasm test tokens. Classic assets on mainnet are SAC tokens and must be re-measured.
- No timelock on oracle admin actions.
- `tools/spec-shaker` replaces the `stellar-cli` spec post-processing. Byte equality with a `stellar-cli` build is not verified.
- The DeFindex binary is tested as deployed. It has not been rebuilt from source by OLTA.
- Testnet tokens are plain Soroban tokens without trustlines, so the trustline case is covered locally only.
- On testnet the three multisig keys sit with one person on one machine. Hardware signing of Soroban auth entries is not verified yet.
- The manual test of the buy with a real Freighter wallet is pending. Both combos were signed with throwaway test keys.
- The gate, `admin-multisig.js` and the app are not in this repository.
- The testnet is reset on December 16, 2026.

---

## 5. Testnet versus mainnet

| Topic | Testnet today | Mainnet (planned) |
|---|---|---|
| Code | unaudited | audited commit; report tied to the commit and the wasm hashes; every fix re-audited |
| Build | default build, as deployed (`970c2d4a…`, `c5985074…`, `c00797f9…`) | path-remapped reproducible build (`scripts/build-wasm.sh --reproducible`, `--locked`); hashes published with commit, OS, toolchain and command. Reference hashes of the reproducible build of the audit source, on Windows: oracle `b782890d6743b8bb3023e9441578d3ccf33eb58ea50d9b6d58f4d45cd11e35ea`, router `280830be878320ff86f9a21fea6a74063f83ede6087e89e2ae27adb7d083960d`, guard `28355e32e468757d587f1dff805143531963024674738fe7420d2a4281487993`. A build of this public tree gives other hashes: doc comments and folder names changed. Both sit inside the wasm |
| Keys | throwaway deploy key, then an OLTA test multisig with file keys | OLTA keys on three hardware devices, recovery material offline in two places; custody scheme being decided |
| Admin tool | `admin-multisig.js`, testnet only | a separate mainnet tool with hardware signing and a mandatory multisig anchor, written, reviewed and rehearsed on testnet |
| Vault creation and seed | demo vaults A, B, C: created and seeded in one transaction each. The key-session script still creates, then deposits, in two | create and seed in one transaction (`create_defindex_vault_deposit`) on every asset at target weights; the seed is never withdrawn while the vault lives; amount not decided |
| Who deposits | demo vaults open; router allowlists the demo vaults | OLTA's own funds only, deposited from OLTA's multisig. The deposit helper lists no OLTA vault. Direct deposits into the DeFindex vault remain possible. Opening the vault to others is a later step with its own legal review |
| Oracle | Reflector 900 s; RedStone 46,800 s; 200 bps; EURC single source | RedStone max age tightened (provisional 3,600 s, set after a week of read-only readings); every basket asset with two fresh feeds or a written single-source choice |
| Router | 5 vaults, 15 legs; app 3 vaults | leg cap re-measured by simulation with SAC tokens before any change |
| Tokens | plain Soroban test tokens, no trustlines | classic assets through SAC: trustlines checked before the buy; leftover threshold set in value |
| Rebalance | operator key behind the guard | same contracts; manual or scheduled trigger not decided |
| App guard | server country guard on the buy routes; unknown country allowed; test switch exists | country guard on every mainnet order path; an unknown country refuses share baskets (fail closed); the test switch removed |
| App stores | faucet requires a shared store in production; build rate limit per instance | no faucet on mainnet; any limit that guards value uses a shared store |
| Protocol | testnet protocol 30 | mainnet protocol 30, read on November 26, 2026. Contracts built with soroban-sdk 29.0.1. Tests rerun on November 26, 2026, network on protocol 30 |
| DeFindex | testnet factory, vault wasm `f345228d…` | mainnet factory and vault hash read and checked onchain |
| Monitoring | testnet health script | read-only checks on schedule with an alert channel; any share holder other than OLTA flagged |

**Timeline.** No contract in this repository goes to mainnet before an independent audit. The mainnet steps follow it, with OLTA's own funds only. The basket vault also waits for our company to exist and for a legal opinion. No date is fixed beyond that.

---

## 6. Repository map and how to build and test

### 6.1 Layout

```text
contracts/
  oracle-median/      oracle median contract, unit and property tests
  combo-router/       combo router contract, unit and property tests
  rebalance-guard/    rebalance guard contract, unit and property tests
crates/
  interfaces/         client interfaces of DeFindex, Soroswap, SEP-40 and oracle-median
test-support/
  mocks/              independent mocks: SEP-40 oracle, Soroswap router and pair, vault, strategy
  defindex-bench/     runs the deployed DeFindex vault wasm in the Soroban test host
tools/
  spec-shaker/        wasm spec post-processing (replaces the stellar-cli step)
scripts/
  build-wasm.sh       wasm build of the three contracts (default or --reproducible)
  fetch-defindex-wasm.mjs   read-only download of the DeFindex vault wasm, sha256 checked
  ci-local.sh         the CI steps, run locally
docs/
  ARCHITECTURE.md     this file
.github/workflows/ci.yml    format, fetch, clippy, test, wasm build
```

Not in this repository: the deposit gate source, `admin-multisig.js`, the key-session and deployment scripts and the app source. They sit in private OLTA repositories and are not published yet. Their behavior is described above from that code and cannot be reproduced here. Identifiers in the code keep their original names so that the interfaces match the testnet deployments. A glossary is at the end of the [README](../README.md) and below.

### 6.2 Build and test

Requirements: rustup (the pinned toolchain in `rust-toolchain.toml` installs itself: Rust 1.99.1, target `wasm32v1-none`, clippy and rustfmt) and Node 18 or later for the fetch script.

```bash
# 1. Fetch the DeFindex vault wasm used by the tests (read only, sha256 checked)
node scripts/fetch-defindex-wasm.mjs

# 2. Tests (109 tests: oracle 26, router 35, guard 31, DeFindex bench 17)
cargo test --workspace

# 3. Longer property-test run
PROPTEST_CASES=1000 cargo test --workspace

# 4. Wasm build (three contracts, spec post-processing, sha256)
scripts/build-wasm.sh

# 5. Path-remapped build, intended for mainnet
scripts/build-wasm.sh --reproducible

# Everything CI runs, in the same order
scripts/ci-local.sh
```

DeFindex is licensed under GPL-3.0. This repository holds no DeFindex source and no DeFindex binary. The fetch script reads the vault wasm that the DeFindex testnet factory deploys and checks its hash. See the [README](../README.md) for details and for what to do after a testnet reset.

### 6.3 Glossary of identifiers

| Identifier | Meaning |
|---|---|
| `lecture`, `flux`, `set_flux`, `retirer_flux`, `Aucune` | reading, feed, set feed, remove feed, none |
| `parametres`, `en_pause`, `prolonger` | parameters, paused, extend TTL |
| `proposer_admin`, `accepter_admin` | propose admin, accept admin |
| `combo`, `combo_multi`, `autoriser_vault`, `vault_autorise` | combo buy, multi-token combo, allowlist a vault, vault allowlisted |
| `jeton_paiement`, `montant_total`, `ordres`, `echeance` | payment token, total amount, orders, deadline |
| `jambe`, `reliquat`, `reliquat_max_au_vault`, `sortie_min`, `parts_min` | leg, leftover, leftover left to the vault, minimum output, minimum shares |
| `rebalancer`, `apercu`, `operateur`, `glissement_bps`, `suivi` | rebalance, preview, operator, slippage in bps, bucket state |
| `set_limites`, `volume_max_bps`, `delai_min_s` | set limits, maximum volume, minimum delay |
| `porte-depots`, `deposer`, `retirer`, `sortir_parts`, `autoriser`, `parts` | deposit gate, deposit, withdraw, take shares out, allowlist, shares |
