# Security

## Reporting a vulnerability

Please report vulnerabilities privately to **security@olta.finance** <!-- TODO: confirm this mailbox exists before publication -->. Do not open a public issue.

Include a description, the affected contract and function, steps to reproduce (a failing test is ideal) and the impact you expect. We aim to acknowledge reports within five working days.

Scope: the code in this repository and the testnet deployments listed in the README. Third-party contracts (DeFindex, Soroswap, Reflector, RedStone) have their own disclosure processes.

This repository never holds secret keys. If you find one, report it the same way.

## Status

The contracts are unaudited and run on the Stellar testnet only. An external audit is planned before any mainnet use. Do not use this code with real funds.

## Where an auditor should look first

1. `combo-router`, `traiter_vault`: the router authorises the exact deposit amounts and then calls `deposit` with no call in between (a contract authorisation only covers its next call). Check `montants_depot` against the DeFindex deposit computation, output measurement by balance, the final zero-balance invariant and leftovers.
2. Vault allowlist of the combo router: could an allowlisted vault take more than the funds of the current call?
3. Resource limits: the combo is capped at 5 vaults and 15 legs. Memory per transaction binds before instructions. To be measured again on mainnet with classic asset contracts.
4. `rebalance-guard`: 256-bit conversion, rounding direction (volume rounded up, vault value rounded down), the volume bucket (up to twice the cap over a sliding 24 hours) and the cooldown.
5. `oracle-median`: fallible calls on each source, decimals read on every call, oldest timestamp returned, explicit single-source mode, `upgrade` held by the admin.
6. Storage TTL: who pays rent and when. User calls do not extend instance TTL; admin calls and the public `prolonger` functions do.
7. Leftovers and trustlines: on mainnet a leftover returned to a user without a trustline makes the whole combo fail.
8. Known DeFindex behaviours: no minimum shares on a direct deposit, the first depositor sets the basket composition, a failing strategy blocks withdrawals that need to unwind it, and the combo fails safely on a vault with unlocked gains and a non-zero vault fee.
9. `tools/spec-shaker`: equivalence with a `stellar-cli` build.
10. The DeFindex binary under test (`f345228d…16be`) has not been rebuilt from its published source here.

Assumptions: the vaults have no strategy at the first stage, tokens are standard SEP-41 or Stellar asset contracts, and Soroban forbids re-entry into a contract already on the call stack (tested).
