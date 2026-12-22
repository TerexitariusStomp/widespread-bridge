// mcplaunch.ts — agent-facing objective-launch surface (contribnet D9).
// Machine-interface-first distribution: agents compile objectives into the
// same spec objects humans produce in the web create-flow — the compiler is
// the canonical grammar, cross-implementation consistency pinned by the
// golden vector in the test suite (contribnet packages/launch and this file
// must produce identical hashes for identical inputs, forever).
//
// Non-custodial throughout: wide_launch_submit returns broadcast-ready
// calldata — the agent signs and sends from its own EOA or smart account.
// The bridge never holds keys, never sends launch transactions itself.

import { keccak_256 } from "@noble/hashes/sha3.js";
import type { Env } from "./types";
import { evmCallBatch } from "./evmread";

// ---- canonical template grammar (mirror of contribnet packages/launch) ----

export const LAUNCH_TEMPLATES: Record<string, { dim: string; evalGrammar: object; description: string }> = {
  "ecological-restoration": {
    dim: "ecological",
    evalGrammar: { evidence: ["sensor-attestation", "satellite-diff", "field-sample"], recompute: false, horizonReverifyNs: 90 * 24 * 3600 * 1e9 },
    description: "Wetlands, reforestation, habitat — sensor/satellite evidence packs",
  },
  "open-infrastructure": {
    dim: "knowledge",
    evalGrammar: { evidence: ["forge-commit", "artifact-hash", "spec-compliance"], recompute: true, horizonReverifyNs: 180 * 24 * 3600 * 1e9 },
    description: "Public-goods software, specs, datasets — forge-evidence recomputation",
  },
  "community-capacity": {
    dim: "human",
    evalGrammar: { evidence: ["attested-outcome", "cohort-measure", "independent-observer"], recompute: false, horizonReverifyNs: 90 * 24 * 3600 * 1e9 },
    description: "Local resilience, care, education — attested outcome packs",
  },
  "cultural-preservation": {
    dim: "cultural",
    evalGrammar: { evidence: ["community-attestation", "archive-artifact", "practice-witness"], recompute: false, horizonReverifyNs: 180 * 24 * 3600 * 1e9 },
    description: "Language, craft, memory work — community attestation",
  },
};

const hex = (b: Uint8Array) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");

/** specHash = keccak256(utf8(canonicalJson)) — canonical key order is
 *  load-bearing and matches the contribnet compiler + web create-flow. */
export function compileLaunchSpec(template: string, objective: string, authored: string) {
  const t = LAUNCH_TEMPLATES[template];
  if (!t) return { error: `unknown template — one of: ${Object.keys(LAUNCH_TEMPLATES).join(", ")}` };
  if (!objective || objective.length < 20) return { error: "objective needs at least a sentence of verifiable substance" };
  const specJson = JSON.stringify({ template, dim: t.dim, objective, authored });
  const specHash = "0x" + hex(keccak_256(new TextEncoder().encode(specJson)));
  return { specJson, specHash, dim: t.dim, evalGrammar: t.evalGrammar };
}

/** wide_launch_prepare — natural-language objective → compiled spec, eval
 *  grammar, token params. The one-sentence-launch path exposed to machines. */
export function launchPrepare(a: { template?: string; objective?: string; supplyWhole?: number; tranchePct?: number }) {
  if (!a.template || !a.objective) return { error: "template and objective required" };
  const authored = new Date().toISOString();
  const spec = compileLaunchSpec(a.template, a.objective, authored);
  if ("error" in spec) return spec;
  const supplyWhole = a.supplyWhole ?? 1_000_000;
  const tranchePct = a.tranchePct ?? 50;
  if (tranchePct < 10 || tranchePct > 90) return { error: "tranchePct outside sane bounds — the mechanism refuses degenerate distributions" };
  const supply = BigInt(supplyWhole) * 10n ** 18n;
  const tranche = (supply * BigInt(tranchePct)) / 100n;
  return {
    ...spec,
    token: { supply: supply.toString(), auctionTranche: tranche.toString(), decimals: 18 },
    next: "wide_launch_submit with name/symbol/escrowSafe + the chain — returns broadcast-ready calldata you sign yourself",
  };
}

// ---- chain registry (live deployments; extend as mesh expands) ----

const CHAINS: Record<string, { factory: string; lzEndpoint: string; weth: string; evmChainId: number; rpc: string }> = {
  "base-sepolia": {
    factory: "0x65F2dC100E91F246D26d315810649cfc74561d94",
    lzEndpoint: "0x6EDCE65403992e310A62460808c4b910D972f10f",
    weth: "0x4200000000000000000000000000000000000006",
    evmChainId: 84532,
    rpc: "https://sepolia.base.org",
  },
};

// ---- minimal ABI encoding (no deps — Workers can't bundle viem) ----

function pad32hex(h: string): string {
  return h.replace(/^0x/, "").padStart(64, "0");
}
function encUint(v: bigint): string { return v.toString(16).padStart(64, "0"); }
function encAddr(a: string): string { return pad32hex(a.toLowerCase()); }
function encBytes32(h: string): string { return pad32hex(h); }
function encString(s: string): { head: string; tail: string } {
  const bytes = new TextEncoder().encode(s);
  const len = encUint(BigInt(bytes.length));
  let data = hex(bytes);
  while (data.length % 64 !== 0) data += "0";
  return { head: "", tail: len + data }; // offset written by caller
}

/// launch(string,string,address,address,uint256,bytes32,uint96,address,uint96,uint256,address)
/// selector computed once against the canonical signature.
const LAUNCH_SEL = "0x" + hex(keccak_256(new TextEncoder().encode(
  "launch(string,string,address,address,uint256,bytes32,uint96,address,uint96,uint256,address)"
))).slice(0, 8);

/** wide_launch_submit — compile + encode broadcast-ready calldata. The
 *  agent signs and sends from its own account; chain selection per the
 *  registry, params per the mechanism's honest derivation. */
export function launchSubmit(a: {
  template?: string; objective?: string; name?: string; symbol?: string;
  chain?: string; escrowSafe?: string; supplyWhole?: number; tranchePct?: number;
  minRaiseWei?: string; auctionSeconds?: number;
}) {
  if (!a.name || !a.symbol || !a.escrowSafe) return { error: "name, symbol, escrowSafe required" };
  if (!/^0x[0-9a-fA-F]{40}$/.test(a.escrowSafe)) return { error: "escrowSafe must be a checksummed-or-lower hex address — the objective's own Safe" };
  const prep = launchPrepare(a);
  if ("error" in prep && !("specHash" in prep)) return prep;
  const p = prep as { specHash: string; token: { supply: string; auctionTranche: string } };
  const ch = CHAINS[a.chain ?? "base-sepolia"];
  if (!ch) return { error: `chain unsupported — one of: ${Object.keys(CHAINS).join(", ")}` };

  // static head: 9 static words + 2 string offsets; strings tail-encoded
  const nameEnc = encString(a.name);
  const symEnc = encString(a.symbol.toUpperCase());
  const headWords = 11;
  const nameOff = headWords * 32;
  const symOff = nameOff + (nameEnc.tail.length / 2);
  const minRaise = BigInt(a.minRaiseWei ?? "5000000000000000"); // 0.005 WETH default
  const auctionSeconds = BigInt(a.auctionSeconds ?? 3 * 86400);

  const data = LAUNCH_SEL +
    encUint(BigInt(nameOff)) +
    encUint(BigInt(symOff)) +
    encAddr(ch.lzEndpoint) +
    encAddr(a.escrowSafe!) +          // delegate = escrow at this tier
    encUint(BigInt(p.token.supply)) +
    encBytes32(p.specHash) +
    encUint(BigInt(p.token.auctionTranche)) +
    encAddr(ch.weth) +
    encUint(minRaise) +
    encUint(auctionSeconds) +
    encAddr(a.escrowSafe!) +
    nameEnc.tail + symEnc.tail;

  return {
    broadcast: {
      chain: a.chain ?? "base-sepolia", evmChainId: ch.evmChainId,
      to: ch.factory, data, value: "0",
      note: "sign + send from your own EOA or smart account — the bridge never holds keys. Objective spec hash is bound immutably into the token.",
    },
    specHash: p.specHash,
    then: "wide_launch_status with the launchId once mined — the auction opens immediately",
  };
}

// launches(uint256) return layout: token, biddingToken, auctionId,
// objectiveSpecHash, escrowSafe, graduated
const LAUNCHES_SEL = "0x" + hex(keccak_256(new TextEncoder().encode("launches(uint256)"))).slice(0, 8);

/** wide_launch_status — chain truth about a launch: token, auction,
 *  graduation state. No bridge custody of the answer — raw chain reads. */
export async function launchStatus(a: { launchId?: string; chain?: string }) {
  if (!a.launchId) return { error: "launchId required" };
  const ch = CHAINS[a.chain ?? "base-sepolia"];
  if (!ch) return { error: "chain unsupported" };
  const id = BigInt(a.launchId);
  const [raw] = await evmCallBatch(ch.rpc, [
    { to: ch.factory, data: LAUNCHES_SEL + encUint(id) },
  ]);
  if (!raw || raw === "0x") return { error: "launch not found on-chain (or rpc degraded)" };
  const w = raw.replace(/^0x/, "");
  const word = (i: number) => w.slice(i * 64, (i + 1) * 64);
  const addr = (i: number) => "0x" + word(i).slice(24);
  return {
    launchId: a.launchId,
    chain: a.chain ?? "base-sepolia",
    token: addr(0),
    biddingToken: addr(1),
    auctionId: BigInt("0x" + word(2)).toString(),
    objectiveSpecHash: "0x" + word(3),
    escrowSafe: addr(4),
    graduated: BigInt("0x" + word(5)) === 1n,
    verified: "read directly from chain — not bridge opinion",
  };
}

/** wide_objective_progress — certified-progress reads. At this tier the
 *  progress signal composes chain truth (graduation, pool existence) with
 *  the canister's certified capacity reads when configured. Every claim
 *  is verifiable — the differentiator made mechanical (D9). */
export async function objectiveProgress(env: Env, a: { launchId?: string; chain?: string }) {
  const st = await launchStatus(a);
  if ("error" in st) return st;
  const canister = (env as { CANISTER_URL?: string }).CANISTER_URL;
  const out: Record<string, unknown> = { ...st, progress: {} };
  const prog = out.progress as Record<string, unknown>;
  prog.graduated = st.graduated;
  prog.lifecycle = st.graduated ? "graduated — locked liquidity live, fee stream accruing to escrow" : "auction-or-pre-graduation";
  if (canister) {
    const specHash = (st as { objectiveSpecHash?: string }).objectiveSpecHash;
    const r = await fetch(`${canister.replace(/\/$/, "")}/api/records/launch`).catch(() => null);
    prog.canisterRegistry = r && r.ok ? "reachable — certified reads live" : "unreachable";
    prog.verification = specHash
      ? `work markets bind against specHash ${specHash} — capacity deltas certify through /api/markets/*`
      : undefined;
  } else {
    prog.canisterRegistry = "CANISTER_URL not configured on this bridge — chain truth above remains verifiable regardless";
  }
  return out;
}
