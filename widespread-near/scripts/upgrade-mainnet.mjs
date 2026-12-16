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
const requiredYocto = storageYocto + GAS_RESERVE_YOCTO;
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
