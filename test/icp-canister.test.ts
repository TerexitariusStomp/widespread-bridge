// icp-canister.test.ts — worker-side port of the market canister's
// verification surface, run against the icpmock JSON-arg contract.
// Mirrors canisters/market/tests/pocket_ic.rs — when that file changes,
// the mock + these assertions are the worker-side canary.

import { describe, expect, it } from "vitest";
import { makeMarketCanister } from "./icpmock";

const BOUNTY = "100000000";
const CLAIM_BUDGET = "10000000";
const BOND = "5000000";
const VERDICT_STAKE = "2500000";

function settled(c: ReturnType<typeof makeMarketCanister>,
  opts: { spec?: string; quorum?: number } = {}) {
  const mid = c.createMarket(BOUNTY, "sha256:t", opts.spec ?? null,
    null, null, null, null, null, null, null,
    opts.quorum ?? null, null, null, null, false);
  const cid = c.shipClaim(CLAIM_BUDGET, mid, "h1");
  c.registerOracle(BOND, "pk1");
  c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 95, "pk1");
  return { mid, cid };
}

describe("lifecycle", () => {
  it("releases with juror share carved from the fee", () => {
    const c = makeMarketCanister();
    const { mid, cid } = settled(c);
    const rel = JSON.parse(c.release(mid, null, null, cid));
    // 100M locked: fee = 2% = 2M; juror = 50% of fee = 1M; net = 97M
    expect(rel.fee).toBe("2000000");
    expect(rel.jurorPool).toBe("1000000");
    expect(rel.net).toBe("97000000");
    const m = JSON.parse(c.getMarket(mid));
    expect(m.status).toBe("paid");
    expect(m.winningClaimId).toBe(cid);
  });

  it("quorum blocks release until enough accepts", () => {
    const c = makeMarketCanister();
    const mid = c.createMarket(BOUNTY, "sha256:t", null,
      null, null, null, null, null, null, null,
      2, null, null, null, false);
    const cid = c.shipClaim(CLAIM_BUDGET, mid, "h1");
    c.registerOracle(BOND, "pk1");
    c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 95, "pk1");
    // 1 accept < quorumM 2 → release reverts
    expect(() => c.release(mid, null, null, cid)).toThrow();
    // second seat pushes it over
    c.registerOracle(BOND, "pk2");
    c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 90, "pk2");
    const rel = JSON.parse(c.release(mid, null, null, cid));
    expect(rel.status).toBe("paid");
  });

  it("tally reports unanimousHighConf only on clean quorum", () => {
    const c = makeMarketCanister();
    const mid = c.createMarket(BOUNTY, "sha256:t", null,
      null, null, null, null, null, null, null,
      2, null, null, null, false);
    const cid = c.shipClaim(CLAIM_BUDGET, mid, "h1");
    c.registerOracle(BOND, "pk1");
    let tally = JSON.parse(
      c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 95, "pk1"));
    expect(tally.unanimousHighConf).toBe(false);
    c.registerOracle(BOND, "pk2");
    tally = JSON.parse(
      c.submitVerdict(VERDICT_STAKE, mid, cid, "reject", 80, "pk2"));
    // a reject in the tally — not unanimous even at quorum
    expect(tally.unanimousHighConf).toBe(false);
  });
});

describe("domain packs — evalCheck", () => {
  it("assembles verdicts from leg results", () => {
    const c = makeMarketCanister();
    const all = JSON.parse(c.evalCheck("regnet-eval", JSON.stringify({
      price_oracle: { pass: true }, mcap_band: { pass: true },
      slippage: { pass: true }, token_age: { pass: true },
      chain_compat: { pass: true },
    })));
    expect(all.verdict).toBe("pass");
    const regen = JSON.parse(c.evalCheck("regnet-eval", JSON.stringify({
      price_oracle: { pass: true }, mcap_band: { pass: false },
      slippage: { pass: true }, token_age: { pass: true },
      chain_compat: { pass: true },
      contract_screen: { pass: false }, // advisory — doesn't block
    })));
    expect(regen.verdict).toBe("fail");
    expect(regen.failedLegs).toContain("mcap_band");
    expect(regen.failedOptionalLegs).toContain("contract_screen");
  });

  it("missing required legs fail; unknown legs are surfaced", () => {
    const c = makeMarketCanister();
    const r = JSON.parse(c.evalCheck("issue-bug", JSON.stringify({
      fix_verified: { pass: true }, bogus: { pass: true },
    })));
    expect(r.verdict).toBe("fail");
    expect(r.missingLegs).toContain("issue_reproduced");
    expect(r.unknownLegs).toContain("bogus");
  });
});

describe("MORE layer — capacity index + horizon", () => {
  it("books capacity deltas on settle; untagged goes to honest dim", () => {
    const c = makeMarketCanister();
    const s1 = settled(c, { spec: '{"capacity":{"dim":"ecological","delta":10}}' });
    c.release(s1.mid, null, null, s1.cid);
    const s2 = settled(c); // no spec.capacity → unverifiable-contribution
    c.release(s2.mid, null, null, s2.cid);
    const ci = JSON.parse(c.capacityIndex());
    const dims = Object.fromEntries(
      ci.dims.map((d: { dim: string; total: number }) => [d.dim, d.total]));
    expect(dims.ecological).toBe(10);
    expect(dims["unverifiable-contribution"]).toBe(1);
  });

  it("horizon entries flag due after the declared window", () => {
    const c = makeMarketCanister();
    const { mid, cid } = settled(c,
      { spec: '{"capacity":{"dim":"human","delta":3,"horizonDays":1}}' });
    c.release(mid, null, null, cid);
    c._advanceTime(90_000); // > 1 day
    const m = JSON.parse(c.getMarket(mid));
    expect(m.horizonCheck).toBe("due");
  });
});

describe("futarchy decision markets", () => {
  it("resolves pass when the measured dim moves past minDelta", () => {
    const c = makeMarketCanister();
    const { mid, cid } = settled(c,
      { spec: '{"futarchy":{"dim":"ecological","minDelta":5,"horizonDays":1}}' });
    c.release(mid, null, null, cid);
    // baseline captured at settle; nothing moved yet
    let ci = JSON.parse(c.capacityIndex());
    const fe = ci.pendingReverify.find((e: { kind?: string }) => e.kind === "futarchy");
    expect(fe.baseline).toBe(0);
    // ecological capacity lands via a second market
    const w = settled(c, { spec: '{"capacity":{"dim":"ecological","delta":10}}' });
    c.release(w.mid, null, null, w.cid);
    c._advanceTime(90_000);
    const m = JSON.parse(c.getMarket(mid));
    expect(m.futarchyOutcome.pass).toBe(true);
    expect(m.futarchyOutcome.measured).toBe(10);
    // queue entry consumed
    ci = JSON.parse(c.capacityIndex());
    expect(ci.pendingReverify.some((e: { kind?: string }) => e.kind === "futarchy"))
      .toBe(false);
  });

  it("resolves false when the dim stalls — negative evidence flows", () => {
    const c = makeMarketCanister();
    const { mid, cid } = settled(c,
      { spec: '{"futarchy":{"dim":"human","minDelta":5,"horizonDays":1}}' });
    c.release(mid, null, null, cid);
    c._advanceTime(90_000);
    const m = JSON.parse(c.getMarket(mid));
    expect(m.futarchyOutcome.pass).toBe(false);
    expect(m.futarchyOutcome.measured).toBe(0);
  });
});

describe("drill e2e — full earn loop", () => {
  it("bounty → claim → quorum verdicts → release → capacity booked", () => {
    const c = makeMarketCanister();
    // funder posts a capacity-tagged bounty
    const mid = c.createMarket(BOUNTY, "sha256:job",
      '{"capacity":{"dim":"knowledge","delta":4,"horizonDays":2}}',
      null, null, null, null, null, null, null,
      2, null, null, null, false);
    // worker ships a claim
    const cid = c.shipClaim(CLAIM_BUDGET, mid, "sha256:work");
    // two juror seats vote accept — quorum 2
    c.registerOracle(BOND, "juror-1");
    c.registerOracle(BOND, "juror-2");
    c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 95, "juror-1");
    const t = JSON.parse(
      c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 90, "juror-2"));
    expect(t.unanimousHighConf).toBe(true);
    // payer releases — money + capacity both land
    const rel = JSON.parse(c.release(mid, null, null, cid));
    expect(rel.net).toBe("97000000");
    const ci = JSON.parse(c.capacityIndex());
    const dims = Object.fromEntries(
      ci.dims.map((d: { dim: string; total: number }) => [d.dim, d.total]));
    expect(dims.knowledge).toBe(4);
    // horizon re-verification is queued for the declared window
    expect(ci.pendingReverify.some(
      (e: { marketId?: string }) => e.marketId === mid)).toBe(true);
  });
});

describe("KV-state replay", () => {
  it("imports preserve ids, advance nextId, and settle normally", () => {
    const c = makeMarketCanister();
    c.importMarket(JSON.stringify({
      marketId: "41", payer: "legacy-payer", locked: BOUNTY,
      specHash: "sha256:kv", spec: "{}", status: "open",
      oracleQuorumM: 1 }));
    c.importClaim(JSON.stringify({
      marketId: "41", claimId: "7", claimant: "legacy-worker",
      claimHash: "sha256:kv", status: "pending", attested: true }));
    const m = JSON.parse(c.getMarket("41"));
    expect(m.imported).toBe(true);
    expect(m.status).toBe("open");
    // fresh ids never collide with replayed numeric ids
    const fresh = c.createMarket(BOUNTY, "sha256:n", null,
      null, null, null, null, null, null, null,
      null, null, null, null, false);
    expect(Number(fresh)).toBeGreaterThan(41);
    // replayed claims settle through the normal path
    c.registerOracle(BOND, "pk1");
    c.submitVerdict(VERDICT_STAKE, "41", "7", "accept", 95, "pk1");
    const rel = JSON.parse(c.release("41", null, null, "7"));
    expect(rel.net).toBe("97000000");
    expect(JSON.parse(c.getMarket("41")).status).toBe("paid");
  });
});

describe("mirror lifecycle", () => {
  it("listed → claimed → paid via the market's own transition", () => {
    const c = makeMarketCanister();
    c.publishMirror("ext-9", "https://x/bounty/9", null, "listed");
    const mid = c.createMarket(BOUNTY, "sha256:m", null,
      null, null, null, null, null, null, null,
      null, null, null, null, false);
    const cid = c.shipClaim(CLAIM_BUDGET, mid, "h");
    expect(c.linkMirrorClaim("ext-9", mid, cid)).toBe(true);
    expect(JSON.parse(c.listMirrors()).mirrors[0].status).toBe("claimed");
    c.registerOracle(BOND, "pk1");
    c.submitVerdict(VERDICT_STAKE, mid, cid, "accept", 95, "pk1");
    c.release(mid, null, null, cid);
    const mir = JSON.parse(c.listMirrors()).mirrors[0];
    expect(mir.status).toBe("paid");
    // resolved mirrors can't be re-claimed
    expect(() => c.linkMirrorClaim("ext-9", mid, "2")).toThrow();
  });
});
