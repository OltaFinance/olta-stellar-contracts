#!/usr/bin/env node
// Downloads the DeFindex vault wasm used by the test bench, read only, and checks its sha256.
//
// Why: test-support/defindex-bench runs the vault binary that is deployed on the Stellar testnet,
// not a rewrite. That binary is GPL-3.0 DeFindex code, so it is not stored in this repository.
// This script fetches it at test time with one public RPC call (getLedgerEntries). No key, no
// transaction, no dependency (Node 18 or later).
//
//   node scripts/fetch-defindex-wasm.mjs                 (from the repository root)
//   SOROBAN_RPC_URL=<url> node scripts/fetch-defindex-wasm.mjs
//
// Expected hash: hashes.defindex_vault in defindex-io/stellar-contracts public/testnet.contracts.json
// (commit 529f7c50). The Stellar testnet is reset from time to time: if the code entry is gone,
// point SOROBAN_RPC_URL at a network where the same wasm hash is uploaded. The sha256 check makes
// the source of the bytes irrelevant.
import { createHash } from 'node:crypto'
import { mkdirSync, writeFileSync, existsSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const HASH = 'f345228dca59c6605789620e9ec62ff4847a0927c33dac7581a955fe746016be'
const RPC = process.env.SOROBAN_RPC_URL || 'https://soroban-testnet.stellar.org'
const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
const OUT = process.env.DEFINDEX_VAULT_WASM || join(ROOT, 'test-support/defindex-bench/wasm/defindex_vault_f345228d.wasm')

const sha256 = (b) => createHash('sha256').update(b).digest('hex')

if (existsSync(OUT) && sha256(readFileSync(OUT)) === HASH) {
  console.log(`DeFindex vault wasm already present and valid: ${OUT}`)
  process.exit(0)
}

// LedgerKey XDR for CONTRACT_CODE (type 7) followed by the 32-byte code hash.
const key = Buffer.concat([Buffer.from([0, 0, 0, 7]), Buffer.from(HASH, 'hex')]).toString('base64')

const res = await fetch(RPC, {
  method: 'POST',
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'getLedgerEntries', params: { keys: [key] } }),
})
if (!res.ok) throw new Error(`RPC HTTP ${res.status}`)
const body = await res.json()
if (body.error) throw new Error(`RPC error: ${JSON.stringify(body.error)}`)
const entries = body.result?.entries || []
if (!entries.length) throw new Error(`code ${HASH} not found on ${RPC} (testnet reset?)`)

// LedgerEntryData XDR: type (u32 = 7), ContractCodeEntry { ext, hash[32], code<> }.
const x = Buffer.from(entries[0].xdr, 'base64')
let o = 0
const u32 = () => { const v = x.readUInt32BE(o); o += 4; return v }
if (u32() !== 7) throw new Error('unexpected ledger entry type')
const ext = u32()
if (ext === 1) o += 4 + 4 + 10 * 4 // v1: ExtensionPoint, then ContractCodeCostInputs (ExtensionPoint + ten u32)
else if (ext !== 0) throw new Error(`unknown ContractCodeEntry ext ${ext}`)
o += 32 // hash
const len = u32()
const code = x.subarray(o, o + len)

const got = sha256(code)
if (got !== HASH) throw new Error(`unexpected sha256 ${got}`)
mkdirSync(dirname(OUT), { recursive: true })
writeFileSync(OUT, code)
console.log(`DeFindex vault wasm: ${code.length} bytes, sha256 ${got} OK, ledger ${body.result.latestLedger}, saved to ${OUT}`)
