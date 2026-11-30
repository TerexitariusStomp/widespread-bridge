// icpmock.ts — behavioral mock of the widespread-icp market canister's
// JSON-arg API, for worker-side tests. Mirrors the *contract* the Rust
// canister exposes — JSON strings in, JSON strings out, same shapes —
// not its storage internals. Numbers that tests assert (fee split,
// quorum, capacity deltas, futarchy resolution) are exact; staking
// mechanics are simplified (payment accepted, balance tracked).
//
// Mirrors canisters/market/src/lib.rs as of the dual-home port. When the
// canister API changes, this mock is the worker-side canary.

export type Json = Record<string, unknown>;

const FEE_BPS = 200n;          // 2%
const JUROR_SHARE_BPS = 5000n; // 50% of fee
const DEFAULT_QUORUM_M = 1;
const CAP_DIMS = ["ecological", "human", "knowledge",
  "institutional", "machine", "unverifiable-contribution"];

interface MockState {
  markets: Map<string, Json>;
  claims: Map<string, Json>;
  claimOrder: Map<string, string[]>;
  oracles: Map<string, Json>;
  credits: Map<string, bigint>;
  packs: Map<string, Json>;
  mirrors: Map<string, Json>;
  cap: Map<string, number>;
  reverify: Json[];
  nextId: number;
  timeNs: bigint;
}

function j(v: unknown): string { return JSON.stringify(v); }

const SEEDED_PACKS: Record<string, { legs: { id: string; required: boolean }[]; verdictRule: string }> = {
  "regnet-eval": { verdictRule: "all_required", legs: [
    { id: "price_oracle", required: true }, { id: "mcap_band", required: true },
    { id: "slippage", required: true }, { id: "token_age", required: true },
    { id: "holder_count", required: false }, { id: "team_active", required: false },
    { id: "proof_of_impact", required: false }, { id: "contract_screen", required: false },
    { id: "chain_compat", required: true },
  ] },
  "tasern-impact": { verdictRule: "all_required", legs: [
    { id: "receipt", required: true },
  ] },
  "issue-bug": { verdictRule: "all_required", legs: [
    { id: "issue_reproduced", required: true }, { id: "fix_verified", required: true },
  ] },
  "regnet-health": { verdictRule: "all_required", legs: [
    { id: "still_listed", required: true }, { id: "impact_continuing", required: true },
  ] },
  "futarchy-admission": { verdictRule: "all_required", legs: [
    { id: "prediction_resolved", required: true }, { id: "market_liquid", required: true },
  ] },
  "zealy-quest": { verdictRule: "all_required", legs: [
    { id: "platform_confirmed", required: true }, { id: "evidence_sane", required: true },
  ] },
  "deploy-verify": { verdictRule: "all_required", legs: [
    { id: "receipt", required: true }, { id: "deployed_as_declared", required: true },
  ] },
  "commission-booth": { verdictRule: "all_required", legs: [
    { id: "service_delivered", required: true }, { id: "buyer_satisfied", required: true },
  ] },
};

export function makeMarketCanister() {
  const state: MockState = {
    markets: new Map(), claims: new Map(), claimOrder: new Map(),
    oracles: new Map(), credits: new Map(), packs: new Map(),
    mirrors: new Map(), cap: new Map(), reverify: [], nextId: 1, timeNs: 0n,
  };
  for (const [id, p] of Object.entries(SEEDED_PACKS)) {
    state.packs.set(id, { name: id, active: true, ...p });
  }

  const fail = (msg: string): never => { throw new Error(msg); };
  const market = (id: string): Json =>
    state.markets.get(id) ?? fail("market not open");
  const spec_of = (m: Json): Json => {
    const s = m.spec;
    if (s && typeof s === "object") return s as Json;
    if (typeof s === "string" && s) { try { return JSON.parse(s); } catch { /* fall */ } }
    return {};
  };

  function record_capacity(m: Json) {
    const spec = spec_of(m);
    const cap = (spec.capacity ?? {}) as Json;
    let dim = String(cap.dim ?? "");
    if (!CAP_DIMS.slice(0, 5).includes(dim)) dim = "unverifiable-contribution";
    const delta = Number(cap.delta ?? 1);
    state.cap.set(dim, (state.cap.get(dim) ?? 0) + delta);
    const horizon = Number(cap.horizonDays ?? 0);
    if (horizon > 0) {
      state.reverify.push({ marketId: m.marketId, dim, delta,
        dueNs: (state.timeNs + BigInt(Math.floor(horizon * 86_400_000))).toString() });
    }
    const f = spec.futarchy as Json | undefined;
    if (f && CAP_DIMS.slice(0, 5).includes(String(f.dim ?? ""))
        && Number(f.horizonDays ?? 0) > 0) {
      const fdim = String(f.dim);
      state.reverify.push({ marketId: m.marketId, kind: "futarchy", dim: fdim,
        baseline: state.cap.get(fdim) ?? 0,
        minDelta: Number(f.minDelta ?? 1),
        dueNs: (state.timeNs + BigInt(Math.floor(Number(f.horizonDays) * 86_400_000))).toString() });
    }
  }

  function sync_mirrors(mid: string, m: Json) {
    const st = String(m.status ?? "");
    if (!["paid", "refunded", "expired"].includes(st)) return;
    for (const r of state.mirrors.values()) {
      const open = ["listed", "claimed", "funded", "seeking-funder"]
        .includes(String(r.status));
      if (r.marketId === mid && open) r.status = st;
    }
  }

  const api = {
    // ---- lifecycle ----
    createMarket(...a: unknown[]): string {
      const [payment, specHash, spec] = a as [string, string?, string?];
      const quorumM = (a[10] as number | null) ?? DEFAULT_QUORUM_M;
      const locked = BigInt(payment);
      if (locked <= 0n) fail("market must be funded");
      const id = String(state.nextId++);
      const m: Json = { marketId: id, status: "open", locked: payment,
        specHash: specHash ?? null, spec: spec ?? null,
        oracleQuorumM: quorumM, payer: "payer" };
      state.markets.set(id, m);
      state.claimOrder.set(id, []);
      return id;
    },
    shipClaim(...a: unknown[]): string {
      const [_pay, marketId, claimHash] = a as [string, string, string?];
      const m = market(marketId);
      if (m.status !== "open") fail("market not open");
      const order = state.claimOrder.get(marketId)!;
      const cid = String(order.length + 1);
      const contributors = a[12];
      const c: Json = { claimId: cid, marketId, claimHash: claimHash ?? null,
        claimant: "claimant", status: "pending",
        contributors: contributors ?? [] };
      state.claims.set(`${marketId}:${cid}`, c);
      order.push(cid);
      return cid;
    },
    registerOracle(_payment: string, pubkey: string): string {
      state.oracles.set(pubkey, { pubkey, active: true, bonded: true });
      return j({ pubkey, active: true });
    },
    submitVerdict(...a: unknown[]): string {
      const [_pay, marketId, claimId, verdict] =
        a as [string, string, string, string];
      const m = market(marketId);
      const quorum = Number(m.oracleQuorumM ?? DEFAULT_QUORUM_M);
      const c = state.claims.get(`${marketId}:${claimId}`) ?? fail("no claim");
      const vs = ((c.verdicts ?? []) as Json[]).slice();
      vs.push({ verdict, conf: a[4] ?? null, pk: a[5] });
      c.verdicts = vs;
      const accepts = vs.filter((v) => v.verdict === "accept").length;
      const rejects = vs.filter((v) => v.verdict === "reject").length;
      const unanimousHighConf = accepts >= quorum && rejects === 0;
      c.tally = { accepts, rejects, quorumM: quorum, unanimousHighConf };
      return j(c.tally);
    },
    release(...a: unknown[]): string {
      const [marketId, , , winningClaimId] =
        a as [string, string?, string?, string?];
      const m = market(marketId);
      if (m.status !== "open") fail("market not open");
      const quorum = Number(m.oracleQuorumM ?? DEFAULT_QUORUM_M);
      const cid = winningClaimId;
      const c = cid ? state.claims.get(`${marketId}:${cid}`) : undefined;
      const tally = (c?.tally ?? { accepts: 0 }) as Json;
      if (Number(tally.accepts ?? 0) < quorum) fail("no quorum");
      const locked = BigInt(String(m.locked));
      const fee = locked * FEE_BPS / 10000n;
      const juror = fee * JUROR_SHARE_BPS / 10000n;
      const net = locked - fee - juror;
      m.status = "paid";
      m.winningClaimId = cid ?? null;
      sync_mirrors(String(m.marketId), m);
      record_capacity(m);
      return j({ net: net.toString(), fee: fee.toString(),
        jurorPool: juror.toString(), marketId, status: "paid" });
    },

    // ---- reads ----
    getMarket(id: string): string { return j(market(id)); },
    listOpen(): string {
      return j({ markets: [...state.markets.values()]
        .filter((m) => m.status === "open"), total:
        [...state.markets.values()].filter((m) => m.status === "open").length });
    },
    capacityIndex(): string {
      return j({ dims: CAP_DIMS.map((d) => ({ dim: d,
          total: state.cap.get(d) ?? 0 })),
        pendingReverify: state.reverify });
    },

    // ---- packs ----
    evalCheck(packName: string, legsJson: string): string {
      const pack = state.packs.get(packName);
      if (!pack) return j({ error: "pack not found" });
      const legs = JSON.parse(legsJson) as Record<string, Json>;
      const spec = (pack.legs ?? []) as { id: string; required: boolean }[];
      const evaluated: string[] = []; const failedLegs: string[] = [];
      const failedOptionalLegs: string[] = []; const missingLegs: string[] = [];
      const unknownLegs: string[] = [];
      for (const l of spec) {
        const r = legs[l.id];
        if (!r) { if (l.required) missingLegs.push(l.id); continue; }
        evaluated.push(l.id);
        if (r.pass === false) {
          (l.required ? failedLegs : failedOptionalLegs).push(l.id);
        }
      }
      for (const k of Object.keys(legs)) {
        if (!spec.some((l) => l.id === k)) unknownLegs.push(k);
      }
      const rule = String(pack.verdictRule ?? "all_required");
      const verdict =
        rule === "any_required"
          ? (evaluated.length === 0 || failedLegs.length === evaluated.filter(
              (id) => spec.find((l) => l.id === id)?.required).length
              ? "fail" : "pass")
          : (failedLegs.length === 0 && missingLegs.length === 0
              ? "pass" : "fail");
      return j({ pack: packName, verdict, evaluated, failedLegs,
        failedOptionalLegs, missingLegs, unknownLegs });
    },

    // ---- state replay + mirrors (controller-gated on the canister) ----
    importMarket(marketJson: string): string {
      const m = JSON.parse(marketJson) as Json;
      const mid = String(m.marketId ?? "");
      if (!mid) fail("marketId required");
      m.imported = true;
      m.status = m.status ?? "open";
      state.markets.set(mid, m);
      if (!state.claimOrder.has(mid)) state.claimOrder.set(mid, []);
      const n = Number(mid);
      if (!Number.isNaN(n) && n >= state.nextId) state.nextId = n + 1;
      return j({ marketId: mid, imported: true });
    },
    importClaim(claimJson: string): string {
      const c = JSON.parse(claimJson) as Json;
      const mid = String(c.marketId ?? ""), cid = String(c.claimId ?? "");
      if (!mid || !cid) fail("marketId+claimId required");
      c.imported = true;
      state.claims.set(`${mid}:${cid}`, c);
      const order = state.claimOrder.get(mid) ?? [];
      if (!order.includes(cid)) order.push(cid);
      state.claimOrder.set(mid, order);
      return j({ marketId: mid, claimId: cid, imported: true });
    },
    publishMirror(id: string, sourceUrl: string,
      marketId?: string | null, status?: string | null): string {
      const mir = { id, sourceUrl, marketId: marketId ?? null,
        status: status ?? "listed", publishedNs: state.timeNs.toString() };
      state.mirrors.set(id, mir);
      return j(mir);
    },
    linkMirrorClaim(mirrorId: string, marketId: string, claimId: string): boolean {
      const mir = state.mirrors.get(mirrorId) ?? fail("mirror not found");
      market(marketId);
      if (!state.claims.has(`${marketId}:${claimId}`)) fail("claim not found");
      if (!["listed", "funded", "seeking-funder"].includes(String(mir.status)))
        fail("mirror already resolved");
      mir.marketId = marketId; mir.claimId = claimId; mir.status = "claimed";
      return true;
    },
    listMirrors(status?: string | null): string {
      const out = [...state.mirrors.values()]
        .filter((r) => !status || r.status === status);
      return j({ mirrors: out, total: out.length });
    },

    // ---- test helpers (the replica's tick + time, not canister API) ----
    _advanceTime(secs: number) {
      state.timeNs += BigInt(Math.floor(secs * 1000)) * 1_000_000n;
      api._tick();
    },
    _tick() {
      const now = state.timeNs;
      state.reverify = state.reverify.filter((e) => {
        const due = BigInt(String(e.dueNs ?? "0"));
        if (due > now) return true;
        if (e.kind === "futarchy") {
          const cur = state.cap.get(String(e.dim)) ?? 0;
          const measured = cur - Number(e.baseline ?? 0);
          const m = state.markets.get(String(e.marketId));
          if (m) m.futarchyOutcome = { pass: measured >= Number(e.minDelta ?? 1),
            measured, minDelta: e.minDelta, baseline: e.baseline,
            resolvedNs: now.toString() };
          return false; // resolved — consumed
        }
        const m = state.markets.get(String(e.marketId));
        if (m) m.horizonCheck = "due";
        return true;
      });
    },
    _credit(who: string): bigint { return state.credits.get(who) ?? 0n; },
  };
  return api;
}
