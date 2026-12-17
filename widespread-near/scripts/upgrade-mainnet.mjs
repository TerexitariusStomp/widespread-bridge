// upgrade-mainnet.mjs — upgrade the live implicit-account market contract.
// Reads secrets only from ~/.widespread-near-mainnet.json and prints none.
// DRY_RUN=1 reports hash/storage readiness without sending a transaction.
import { Account, KeyPair, KeyPairSigner, JsonRpcProvider } from "near-api-js";
import { createHash } from "crypto";
import { readFileSync } from "fs";
import os from "os";
import path from "path";
import { fileURLToPath } from "url";

const RPC = process.env.NEAR_RPC ?? "https://rpc.mainnet.near.org";
const CREDS = path.join(os.homedir(), ".widespread-near-mainnet.json");
const WASM = path.join(path.dirname(fileURLToPath(import.meta.url)),
  "../contracts/market-rs/target/wasm32-unknown-unknown/release/widespread_market.opt.wasm");
const GAS_RESERVE_YOCTO = 10_000_000_000_000_000_000_000n; // 0.01 NEAR
const creds = JSON.parse(readFileSync(CREDS, "utf8"));
const ACCT = creds.accountId;
const provider = new JsonRpcProvider({ url: RPC });
const acct = new Account(ACCT, provider, new KeyPairSigner(KeyPair.fromString(creds.secretKey)));

async function rpc(method, params) {
  const res = await fetch(RPC, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: "upgrade", method, params }),
  }).then((r) => r.json());
  if (res.error) throw new Error(JSON.stringify(res.error));
  return res.result;
}

const query = (requestType) => rpc("query",
  { request_type: requestType, finality: "final", account_id: ACCT });

async function view(method, args) {
  const res = await rpc("query", {
    request_type: "call_function", finality: "final", account_id: ACCT,
    method_name: method, args_base64: Buffer.from(JSON.stringify(args)).toString("base64"),
  });
  const raw = Buffer.from(res.result ?? []).toString();
  return raw ? JSON.parse(raw) : null;
}

const yocto = (v) => {
  try { return BigInt(v ?? 0); } catch { return 0n; }
};

async function pagedArray(method, args = {}, pageLimit = 200) {
  const out = [];
  for (let from = 0; ; from += pageLimit) {
    const page = await view(method, { ...args, from, limit: pageLimit });
    if (!Array.isArray(page) || page.length === 0) break;
    out.push(...page);
    if (page.length < pageLimit) break;
  }
  return out;
}

async function nativeEncumbrance() {
  if (process.env.SKIP_ENCUMBRANCE_CHECK === "1") {
    return { total: 0n, markets: 0n, claims: 0n, disputes: 0n, oracleBonds: 0n };
  }
  let markets = 0n, claims = 0n, disputes = 0n, oracleBonds = 0n;
  const all = await pagedArray("listAll");
  for (const m of all) {
    const marketId = String(m.marketId ?? "");
    if (m.status === "open" && !m.token) markets += yocto(m.locked);
    const ds = await view("getDisputes", { marketId });
    if (Array.isArray(ds)) {
      for (const d of ds) if (d.status === "open") disputes += yocto(d.bond);
    }
    for (let from = 0; ; from += 200) {
      const page = await view("getClaims", { marketId, from, limit: 200 });
      const rows = Array.isArray(page?.claims) ? page.claims : [];
      for (const c of rows) if (c.status === "pending") claims += yocto(c.storageStake);
      if (!page || rows.length === 0 || from + rows.length >= Number(page.total ?? 0)) break;
    }
  }
  const oracles = await view("listOracles", {});
  if (Array.isArray(oracles)) {
    for (const o of oracles) oracleBonds += yocto(o.bond);
  }
  return { total: markets + claims + disputes + oracleBonds, markets, claims, disputes, oracleBonds };
}

function base58(bytes) {
  const alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
  let zeros = 0;
  while (zeros < bytes.length && bytes[zeros] === 0) zeros++;
  let n = 0n;
  for (const b of bytes) n = n * 256n + BigInt(b);
  let out = "";
  while (n) {
    const q = n / 58n;
    out = alphabet[Number(n - q * 58n)] + out;
    n = q;
  }
  return "1".repeat(zeros) + (out || (zeros ? "" : "1"));
}

const wasm = readFileSync(WASM);
const wasmHash = base58(createHash("sha256").update(wasm).digest());
const account = await query("view_account");
const code = await query("view_code");
const protocol = await rpc("EXPERIMENTAL_protocol_config", { finality: "final" });
const storageYoctoPerByte = BigInt(protocol.runtime_config.storage_amount_per_byte);
const currentBytes = Buffer.from(code.code_base64 ?? "", "base64");
const currentUsage = BigInt(account.storage_usage);
const stateBytes = currentUsage - BigInt(currentBytes.length);
const projectedUsage = stateBytes + BigInt(wasm.length);
const storageYocto = projectedUsage * storageYoctoPerByte;
const encumbrance = await nativeEncumbrance();
const liquidReserveYocto = encumbrance.total + GAS_RESERVE_YOCTO;
const requiredYocto = storageYocto + liquidReserveYocto;
const balanceYocto = BigInt(account.amount);
const near = (x) => Number(x) / 1e24;

console.log(`upgrade plan:
  account:          ${ACCT}
  current code:     ${account.code_hash} (${currentBytes.length} bytes)
  local wasm:       ${wasmHash} (${wasm.length} bytes)
  projected usage:  ${projectedUsage} bytes
  balance:          ${near(balanceYocto).toFixed(6)} NEAR
  storage required: ${near(storageYocto).toFixed(6)} NEAR
  storage rate:     ${near(storageYoctoPerByte).toFixed(8)} NEAR/byte
  open market escrow: ${near(encumbrance.markets).toFixed(6)} NEAR
  pending claim stakes: ${near(encumbrance.claims).toFixed(6)} NEAR
  open dispute bonds: ${near(encumbrance.disputes).toFixed(6)} NEAR
  oracle bonds:     ${near(encumbrance.oracleBonds).toFixed(6)} NEAR
  gas reserve:      ${near(GAS_RESERVE_YOCTO).toFixed(6)} NEAR
  total required:   ${near(requiredYocto).toFixed(6)} NEAR`);

if (account.code_hash === wasmHash) {
  console.log("· already running this exact wasm — nothing to do");
  process.exit(0);
}
if (requiredYocto > balanceYocto) {
  const short = requiredYocto - balanceYocto;
  console.log(`· insufficient funding: short ${near(short).toFixed(6)} NEAR`);
  if (!process.env.DRY_RUN) process.exit(1);
}
if (process.env.DRY_RUN) {
  console.log("· dry run — no transaction sent");
  process.exit(0);
}

console.log("· deploying optimized wasm…");
await acct.deployContract(wasm);
const after = await query("view_account");
if (after.code_hash !== wasmHash) throw new Error(`post-upgrade hash mismatch: ${after.code_hash}`);
console.log(`✓ upgraded ${ACCT} to ${wasmHash}`);
