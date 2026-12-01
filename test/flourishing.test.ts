// flourishing layer — all-life frame: declare validation rules, human
// pack DID attestation, outcome min-subdim bonus, measure_ref re-fetch,
// science surface shape.
import { describe, expect, it, vi, beforeAll } from "vitest";
import { bountyDeclare } from "../src/declare";
import { validateDomain } from "../src/domains/index";
import { scheduleOutcome, submitOutcome } from "../src/outcome";
import { SCIENCE_ROWS } from "../src/science";
import { fakeEnv } from "./mock";
import type { ReviewRecord } from "../src/types";

const env = () => fakeEnv();
const envRec = () => fakeEnv() as unknown as Record<string, string | undefined>;

// generic-URL attestation needs the bind statement in the fetched page —
// the mock serves it for proof urls ending in /bind.
const BIND = "widespread-bind:v1\ndid:did:plc:nurse\nwebsite/nurse.bsky.social";

beforeAll(() => {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input);
    if (url.endsWith("/bind")) return new Response(`<html>${BIND}</html>`);
    if (url.includes("metrics.example.org")) return Response.json({ value: 75 });
    if (url.includes("measure.example.org")) return Response.json({ value: 71 });
    return new Response("nf", { status: 404 });
  }));
});

const CAP_BASE = { dims: ["C_h" as const], evidence_plan: { measure: "wellbeing delta", horizon_days: 30 } };

describe("declare — flourishing validation (all-life)", () => {
  it("accepts human dims with C_h + baseline", async () => {
    const d = await bountyDeclare(env(), { spec: "community care program", amount: "50",
      capacity: { ...CAP_BASE, flourishing: ["health"], framework: "FI",
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "62", measure_ref: "https://measure.example.org/wb/1" } } });
    expect(d.error).toBeUndefined();
    expect(d.canonical).toContain("flourishing: health");
    expect(d.canonical).toContain("framework: FI");
    expect(d.record.capacity?.flourishing).toEqual(["health"]);
  });

  it("non-human dims need C_e, not C_h — biodiversity never needs a human tag", async () => {
    const d = await bountyDeclare(env(), { spec: "riparian habitat restoration", amount: "50",
      capacity: { dims: ["C_e"], flourishing: ["biodiversity", "habitat"],
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "sp index 41" } } });
    expect(d.error).toBeUndefined();
    expect(d.record.capacity?.flourishing).toEqual(["biodiversity", "habitat"]);
  });

  it("rejects human dims without C_h", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { dims: ["C_e"], flourishing: ["health"],
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "b" } } });
    expect(d.error).toMatch(/require C_h/);
  });

  it("rejects non-human dims without C_e", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { dims: ["C_h"], flourishing: ["sentient_welfare"],
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "b" } } });
    expect(d.error).toMatch(/require C_e/);
  });

  it("rejects flourishing without a baseline — deltas need a from", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { ...CAP_BASE, flourishing: ["health"] } });
    expect(d.error).toMatch(/baseline/);
  });

  it("warns (not blocks) on missing measure_ref", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { ...CAP_BASE, flourishing: ["health"],
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "62" } } });
    expect(d.error).toBeUndefined();
    expect(d.warnings?.join(" ")).toMatch(/measure_ref/);
  });

  it("warns on evidence_kind=survey — human_report, never sufficient alone", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { ...CAP_BASE,
        evidence_plan: { ...CAP_BASE.evidence_plan, evidence_kind: "survey" } } });
    expect(d.error).toBeUndefined();
    expect(d.warnings?.join(" ")).toMatch(/human_report/);
  });

  it("rejects unknown flourishing dim names (zod)", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { ...CAP_BASE, flourishing: ["vibes" as never],
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "b" } } });
    expect(d.error).toBeTruthy();
  });
});

describe("human + cultural domain packs", () => {
  const mkt = (fl: string[] = ["health"], metric?: { url: string; threshold: number }) => ({
    id: "m", domain: "human", created_at: Date.now(),
    verification: { class: "platform-url", params: metric ? { metric } : {} },
    capacity: { dims: ["C_h" as const], flourishing: fl as never,
      evidence_plan: { measure: "x", attester: "watcher" as const, attester_paid_by: "protocol" as const, horizon_days: 30 } },
  });
  const attest = (handle = "nurse.bsky.social") => ({
    did: "did:plc:nurse", platform: "website", handle, proof: "https://nurse.example.org/bind",
  });

  it("passes: dims ⊆ declared + independent DID attestation", async () => {
    const v = await validateDomain(mkt() as never,
      { ref: "ipfs://bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4sfolr", actor: "worker1",
        evidence: { flourishing_dims: ["health"], attestation: attest() } }, envRec());
    expect(v.pack).toBe("human");
    expect(v.failures).toEqual([]);
    expect(v.evidence.capacity_dims).toEqual(["C_h"]);
    expect(v.evidence.science_refs).toContain("fai-7dim");
  });

  it("fails: no attestation", async () => {
    const v = await validateDomain(mkt() as never,
      { ref: "ipfs://x", evidence: { flourishing_dims: ["health"] } }, envRec());
    expect(v.failures.join(" ")).toMatch(/attestation/);
  });

  it("fails: attester == claimant — the paid party never attests itself", async () => {
    const v = await validateDomain(mkt() as never,
      { ref: "ipfs://x", actor: "Worker1",
        evidence: { flourishing_dims: ["health"], attestation: attest("worker1") } }, envRec());
    expect(v.failures.join(" ")).toMatch(/independence/);
  });

  it("fails: dims not declared by the funder", async () => {
    const v = await validateDomain(mkt() as never,
      { ref: "ipfs://x",
        evidence: { flourishing_dims: ["financial"], attestation: attest() } }, envRec());
    expect(v.failures.join(" ")).toMatch(/not declared by funder/);
  });

  it("fails: survey alone is human_report — insufficient by itself", async () => {
    const v = await validateDomain(mkt() as never,
      { ref: "ipfs://x", evidence: { flourishing_dims: ["health"], evidence_kind: "survey" } }, envRec());
    expect(v.evidence.human_report).toBe(true);
    expect(v.failures.length).toBeGreaterThan(0);
  });

  it("metric leg: guarded fetch + threshold compare", async () => {
    const v = await validateDomain(mkt(["health"], { url: "https://metrics.example.org/wb", threshold: 70 }) as never,
      { ref: "ipfs://x", evidence: { flourishing_dims: ["health"], attestation: attest() } }, envRec());
    expect(v.failures).toEqual([]);
    expect((v.evidence.metric as { observed: number }).observed).toBe(75);
  });

  it("cultural pack: CID artifact + attestation → C_c", async () => {
    const v = await validateDomain(
      { id: "m", domain: "cultural", verification: { class: "platform-url" },
        capacity: { dims: ["C_c" as const], flourishing: ["meaning" as never] } } as never,
      { ref: "bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4sfolr", actor: "w",
        evidence: { flourishing_dims: ["meaning"], attestation: attest(), tradition: "oral history archive" } }, envRec());
    expect(v.pack).toBe("cultural");
    expect(v.failures).toEqual([]);
    expect(v.evidence.capacity_dims).toEqual(["C_c"]);
  });
});

describe("outcome — non-compensatory bonus (more for all life)", () => {
  function rec(fl: string[], extra: Record<string, unknown> = {}): ReviewRecord {
    return {
      id: "repo/x:1", repo: "repo/x", seq: 1, status: "accepted_unpaid",
      claim: { seq: 1, kind: "ship", actor: "w", hash: "h", payload: {} } as never,
      chain: { valid: true, checked: 1 } as never,
      commits: [], crosscheck: {} as never,
      bounty: {
        repo: "repo/x", amount: "100", currency: "USD", receiver_account: "",
        spec: "habitat + community program", created_at: Date.now(),
        capacity: {
          dims: ["C_e", "C_h"] as never, flourishing: fl as never, ...extra,
          evidence_plan: { measure: "combined delta", baseline: "0",
            attester: "watcher", attester_paid_by: "protocol", horizon_days: 0 },
        },
      },
      adjudication: null, payout: null, writeback: null, reviewed_at: Date.now(),
    } as ReviewRecord;
  }

  it("min-subdim: an unverified dim floors the bonus at 0 — human gains never compensate", async () => {
    const e = env();
    await scheduleOutcome(e, rec(["health", "biodiversity"]));
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_deltas: { health: 0.9 } } });
    expect(r.ok).toBe(true);
    expect(r.outcome?.bonus?.min_delta).toBe(0);
    expect(r.outcome?.bonus?.effective_bps).toBe(0);
  });

  it("min-subdim: bonus scales by the least-improved dim", async () => {
    const e = env();
    await scheduleOutcome(e, rec(["health", "biodiversity"]));
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_deltas: { health: 0.8, biodiversity: 0.4 } } });
    expect(r.outcome?.bonus?.min_delta).toBe(0.4);
    // bonus_bps = 10 + 5*(2-1) = 15 → 15 * 0.4 = 6
    expect(r.outcome?.bonus?.effective_bps).toBe(6);
  });

  it("least_advantaged_bps steers the cap (clamped 10–25)", async () => {
    const e = env();
    await scheduleOutcome(e, rec(["health"], { least_advantaged_bps: 22 }));
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_deltas: { health: 0.5 } } });
    expect(r.outcome?.bonus?.effective_bps).toBe(11); // 22 * 0.5
  });

  it("survey-only evidence halves the bonus cap", async () => {
    const e = env();
    await scheduleOutcome(e, rec(["health"]));
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { evidence_kind: "survey", flourishing_deltas: { health: 0.9 } } });
    expect(r.outcome?.bonus?.survey_only).toBe(true);
    expect(r.outcome?.bonus?.effective_bps).toBe(7); // min(round(15*0.9), floor(15/2))
  });

  it("measure_ref: declare-pinned endpoint fetched at horizon, recorded vs baseline", async () => {
    const e = env();
    const r0 = rec(["health"]);
    r0.bounty!.capacity!.evidence_plan!.measure_ref = "https://measure.example.org/wb/1";
    r0.bounty!.capacity!.evidence_plan!.baseline = "60";
    await scheduleOutcome(e, r0);
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_deltas: { health: 0.5 } } });
    expect(r.outcome?.bonus?.measure?.observed).toBe(71);
    expect(r.outcome?.bonus?.measure?.baseline).toBe(60);
  });
});

describe("/api/science data", () => {
  it("rows carry finding → mechanism → ship-state → source", () => {
    expect(SCIENCE_ROWS.length).toBeGreaterThan(15);
    for (const r of SCIENCE_ROWS) {
      expect(r.id).toBeTruthy();
      expect(r.finding).toBeTruthy();
      expect(r.mechanism).toBeTruthy();
      expect(r.where).toBeTruthy();
      expect(r.source).toBeTruthy();
      expect(typeof r.shipped).toBe("boolean");
    }
    expect(SCIENCE_ROWS.map((r) => r.id)).toContain("fai-7dim");
    expect(SCIENCE_ROWS.map((r) => r.id)).toContain("rof-noncompensatory");
  });
});
