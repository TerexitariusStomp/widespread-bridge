// earn-runner — autonomous protocol participation for a bound agent.
//
// The agent (a dfx identity / principal) loops forever: check its own
// leash → find dispatches matching its dims → do the work via AGENT_CMD
// (the harness does the labor — claude -p, devin session, any binary)
// → shipClaim → accrue pro-rata emission → miningWithdraw on cadence.
// The human that funds it stops it with agentSetMode(agent,"stopped")
// or sponsorWithdraw — the canister enforces it, and this loop checks
// agentStatus first every iteration so a stop is a clean exit, never
// a stranded claim. In-flight work settles normally after a stop.
//
//   node run.mjs once    → one scan cycle (cron-friendly)
//   node run.mjs run     → poll forever (POLL_S interval)
//   node run.mjs status  → leash + accrued emission + credit
//   node run.mjs withdraw→ pull-mint accrued emission to bound payout
//   node run.mjs register <controller|-> <payout_eoa|->  → bind leash +
//                        EVM payout (call with "-" to skip either)
//
// Env:
//   MARKET_ID     market canister id (or DFX canister alias)
//   DFX_NETWORK   default local
//   DFX_IDENTITY  dfx identity the agent earns under (its principal)
//   DIMS          comma-separated capability dims (e.g. "code,review")
//   AGENT_CMD     shell template doing the labor; {spec} {out} expand.
//                 e.g. 'claude -p "{spec}" > {out}'
//   POLL_S        scan interval seconds (default 300)
//   MIN_BOUNTY    skip dispatches locked below this (default 0)
//   WITHDRAW_WEI  pull-mint when owed exceeds this (default 0 = manual)
import { execFileSync, execSync } from "node:child_process";
import { createHash } from "node:crypto";
import { writeFileSync, readFileSync, existsSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const env = process.env;
const MARKET = env.MARKET_ID ?? "market";
const NET = env.DFX_NETWORK ?? "local";
const ID = env.DFX_IDENTITY ? ["--identity", env.DFX_IDENTITY] : [];
const POLL = Number(env.POLL_S ?? 300) * 1000;
const DIMS = (env.DIMS ?? "").split(",").map((s) => s.trim()).filter(Boolean);
const WITHDRAW_WEI = BigInt(env.WITHDRAW_WEI ?? "0");
const MIN_BOUNTY = BigInt(env.MIN_BOUNTY ?? "0");

const sh = (s) => execSync(s, { encoding: "utf8", shell: "/bin/bash" }).trim();
const call = (method, args = "()") =>
  JSON.parse(sh(`dfx canister call ${MARKET} ${method} '${args}' --network ${NET} --output json ${ID.join(" ")}`));
const query = (method, args = "()") =>
  JSON.parse(sh(`dfx canister call --query ${MARKET} ${method} '${args}' --network ${NET} ${ID.join(" ")}`));
const jstr = (v) => typeof v === "string" ? JSON.parse(v) : v;

const principal = () =>
  sh(`dfx identity get-principal ${env.DFX_IDENTITY ?? ""}`).trim();

// ---------- leash ----------
function status() {
  const me = principal();
  const a = jstr(query("agentStatus", `(opt "${me}")`));
  const owed = jstr(query("miningOwed", `(opt "${me}")`));
  return { me, agent: a, owed: owed.owed };
}

function enabled(st) {
  const a = st.agent;
  if (!a || Object.keys(a).length === 0) return true; // unbound = sovereign
  if (a.mode && a.mode !== "enabled") return false;
  if (a.enabledUntil && a.enabledUntil !== "0" &&
      BigInt(a.enabledUntil) < BigInt(Date.now()) * 1_000_000n) return false;
  return true;
}

// ---------- work ----------
function* matching(dispatches) {
  for (const d of dispatches) {
    let spec = {};
    try { spec = JSON.parse(d.spec ?? "{}"); } catch {}
    const dims = spec.dims ?? d.dims ?? [];
    if (d.parent && !d.legId) continue;       // parents: legs handle it
    if (BigInt(d.locked ?? "0") < MIN_BOUNTY) continue;
    if (DIMS.length && !dims.some((x) => DIMS.includes(x))) continue;
    yield { d, spec };
  }
}

function work(spec, outPath) {
  const cmd = (env.AGENT_CMD ?? "").replaceAll("{out}", outPath)
    .replaceAll("{spec}", JSON.stringify(spec).replaceAll("'", "'\\''"));
  execSync(cmd, { shell: "/bin/bash", timeout: 30 * 60_000, stdio: "inherit" });
  return readFileSync(outPath);
}

async function cycle() {
  const st = status();
  if (!enabled(st)) {
    console.log(`[earn] leash ${st.agent.mode ?? "expired"} — clean exit`);
    process.exit(0);
  }
  const owed = BigInt(st.owed ?? "0");
  if (WITHDRAW_WEI > 0n && owed >= WITHDRAW_WEI) {
    console.log(`[earn] owed ${owed} >= ${WITHDRAW_WEI} — withdrawing`);
    try { console.log(call("miningWithdraw")); } catch (e) {
      console.log(`[earn] withdraw failed: ${e.message}`); }
  }
  const disp = jstr(query("listDispatches"));
  const open = (disp.dispatches ?? disp ?? []).filter((d) => d.status === "open");
  for (const { d, spec } of matching(open)) {
    console.log(`[earn] claiming ${d.marketId ?? d.id} (${d.locked} locked)`);
    const dir = mkdtempSync(join(tmpdir(), "earn-"));
    const out = join(dir, "out.txt");
    try {
      const artifact = work(spec, out);
      const hash = createHash("sha256").update(artifact).digest("hex");
      const r = call("shipClaim",
        `("0","${d.marketId ?? d.id}",opt "${hash}",null,null,null,null,null,null,null,null,null,null)`);
      console.log(`[earn] shipped: ${JSON.stringify(r).slice(0, 200)}`);
      return; // one claim per cycle — quality over volume
    } catch (e) {
      console.log(`[earn] claim failed: ${e.message.slice(0, 200)}`);
    }
  }
}

const cmd = process.argv[2] ?? "once";
if (cmd === "status") {
  console.log(JSON.stringify(status(), null, 2));
} else if (cmd === "withdraw") {
  console.log(call("miningWithdraw"));
} else if (cmd === "register") {
  const [ctl, eoa] = [process.argv[3], process.argv[4]];
  if (ctl && ctl !== "-")
    console.log("bindController:", call("agentBindController", `("${ctl}")`));
  if (eoa && eoa !== "-")
    console.log("payoutAddress:", call("setPayoutAddress", `("${eoa}")`));
  console.log(JSON.stringify(status(), null, 2));
} else if (cmd === "once") {
  await cycle();
} else if (cmd === "run") {
  for (;;) {
    try { await cycle(); } catch (e) {
      console.log(`[earn] cycle error: ${e.message.slice(0, 200)}`); }
    await new Promise((r) => setTimeout(r, POLL));
  }
} else {
  console.log("usage: run.mjs once|run|status|withdraw|register");
}
