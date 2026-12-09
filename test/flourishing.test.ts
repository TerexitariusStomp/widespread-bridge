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
    if (url.includes("constitution.example.org")) return new Response("More for all life constitution");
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

  it("carries least_advantaged_bps through declare normalization", async () => {
    const d = await bountyDeclare(env(), { spec: "x", amount: "1",
      capacity: { ...CAP_BASE, flourishing: ["health"], least_advantaged_bps: 2200,
        evidence_plan: { ...CAP_BASE.evidence_plan, baseline: "b" } } });
    expect(d.error).toBeUndefined();
    expect(d.record.capacity?.least_advantaged_bps).toBe(2200);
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

describe("ai-flourishing domain pack — post-training toward all life", () => {
  const mktAi = () => ({
    id: "m", domain: "ai-flourishing", created_at: Date.now(),
    verification: { class: "platform-url", params: {} },
    capacity: {
      dims: ["C_e" as const, "C_k" as const, "C_m" as const],
      flourishing: ["biodiversity" as never, "habitat" as never],
      evidence_plan: { measure: "post-training eval delta", baseline: "base model",
        attester: "watcher" as const, attester_paid_by: "protocol" as const, horizon_days: 30 },
    },
  });
  const attest = () => ({
    did: "did:plc:nurse", platform: "website", handle: "nurse.bsky.social",
    proof: "https://nurse.example.org/bind",
  });
  const validEvidence = () => ({
    post_training_method: "reinforcement_learning",
    objective: {
      statement: "Maximize net flourishing for human and non-human life across ecological timescales.",
      scope: ["human", "ecosystems", "future_generations"],
      constitution_ref: "ipfs://constitution-more-for-all-life",
    },
    flourishing_dims: ["biodiversity", "habitat"],
    evaluator: {
      dims: ["biodiversity", "habitat"], aggregation: "min_subdim",
      rubric_ref: "ipfs://evaluator-rubric", reward_model_ref: "ipfs://reward-model",
    },
    training: {
      dataset_refs: ["ipfs://training-preferences"], run_ref: "ipfs://training-run",
      reward_model_ref: "ipfs://reward-model",
    },
    evaluation: {
      report_ref: "ipfs://evaluation-report", baseline_model: "base-model-v1",
      holdout_ref: "ipfs://holdout-evals",
      flourishing_deltas: { biodiversity: 0.35, habitat: 0.42 },
      holdout_statement: "Holdout tasks were generated after the training-data freeze and never appeared in optimization.",
      independent: attest(),
    },
  });
  const validateAi = async (evidence: Record<string, unknown>, actor = "worker1") =>
    validateDomain(mktAi() as never, { ref: "ipfs://model-card", actor, evidence }, envRec());

  it("passes a complete post-training + independent holdout claim", async () => {
    const v = await validateAi(validEvidence());
    expect(v.pack).toBe("ai-flourishing");
    expect(v.failures).toEqual([]);
    expect(v.evidence.post_training_method).toBe("reinforcement_learning");
    expect(v.evidence.capacity_dims).toEqual(["C_e", "C_k", "C_m"]);
    expect(v.evidence.science_refs).toContain("constitutional-ai");
    expect(v.evidence.science_refs).toContain("ecological-rl");
  });

  it("verifies URL constitutions against their pinned sha256", async () => {
    const evidence = validEvidence();
    evidence.objective = {
      ...(evidence.objective as object),
      constitution_ref: "https://constitution.example.org/more-for-all-life.md",
      constitution_sha256: "2c09b437972f26d91d083ff9a96fa79f8e59af8603c575052b660cd4f6209b50",
    };
    const good = await validateAi(evidence);
    expect(good.failures).toEqual([]);
    expect(good.evidence.constitution_verified).toBe(true);

    evidence.objective = { ...(evidence.objective as object), constitution_sha256: "0".repeat(64) };
    const bad = await validateAi(evidence);
    expect(bad.failures.join(" ")).toMatch(/does not match constitution_ref bytes/);
  });

  it("rejects prompt-only work — prompting is not post-training", async () => {
    const evidence = { ...validEvidence(), post_training_method: "system_prompt" };
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/not post-training/);
  });

  it("rejects compensatory reward aggregation", async () => {
    const evidence = validEvidence();
    evidence.evaluator = { ...(evidence.evaluator as object), aggregation: "weighted_sum" };
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/compensatory aggregation/);
  });

  it("rejects objective scope missing non-human life or long timescales", async () => {
    const evidence = validEvidence();
    evidence.objective = { ...(evidence.objective as object), scope: ["human"] };
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/non-human life/);
    expect(v.failures.join(" ")).toMatch(/long timescales/);
  });

  it("rejects reward-trained claims without a reward/preference/rule artifact", async () => {
    const evidence = validEvidence();
    evidence.training = { dataset_refs: ["ipfs://training-preferences"], run_ref: "ipfs://training-run" };
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/reward_model_ref|preference_model_ref|rule_set_ref/);
  });

  it("rejects holdout leakage into training artifacts", async () => {
    const evidence = validEvidence();
    evidence.evaluation = { ...(evidence.evaluation as object), holdout_ref: "ipfs://training-preferences" };
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/overlaps a training artifact/);
  });

  it("requires numeric per-dim evaluation deltas in [-1,1]", async () => {
    const missing = validEvidence();
    missing.evaluation = { ...(missing.evaluation as object), flourishing_deltas: { biodiversity: 0.3 } };
    const v0 = await validateAi(missing);
    expect(v0.failures.join(" ")).toMatch(/flourishing_deltas\.habitat/);

    const outOfRange = validEvidence();
    outOfRange.evaluation = { ...(outOfRange.evaluation as object), flourishing_deltas: { biodiversity: 1.2, habitat: 0.3 } };
    const v1 = await validateAi(outOfRange);
    expect(v1.failures.join(" ")).toMatch(/flourishing_deltas\.biodiversity/);
  });

  it("rejects missing independent evaluation attestation", async () => {
    const evidence = validEvidence();
    evidence.evaluation = { ...(evidence.evaluation as object), independent: undefined };
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/attestation/);
  });

  it("rejects claims that cover only a cherry-picked subset of declared dims", async () => {
    const evidence = validEvidence();
    evidence.flourishing_dims = ["biodiversity"];
    const v = await validateAi(evidence);
    expect(v.failures.join(" ")).toMatch(/does not cover all funder-declared/);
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
    // bonus_bps = 1000 + 500*(2-1) = 1500 → 1500 * 0.4 = 600
    expect(r.outcome?.bonus?.effective_bps).toBe(600);
  });

  it("least_advantaged_bps steers the cap (clamped 1000–2500)", async () => {
    const e = env();
    await scheduleOutcome(e, rec(["health"], { least_advantaged_bps: 2200 }));
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_deltas: { health: 0.5 } } });
    expect(r.outcome?.bonus?.effective_bps).toBe(1100); // 2200 * 0.5
  });

  it("survey-only evidence halves the bonus cap", async () => {
    const e = env();
    await scheduleOutcome(e, rec(["health"]));
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { evidence_kind: "survey", flourishing_deltas: { health: 0.9 } } });
    expect(r.outcome?.bonus?.survey_only).toBe(true);
    expect(r.outcome?.bonus?.effective_bps).toBe(750); // min(round(1500*0.9), floor(1500/2))
  });

  it("paid party can never self-attest the outcome — claimant actor reaches the pack", async () => {
    const e = env();
    const r0 = rec(["health"]);
    r0.bounty!.capacity!.dims = ["C_h" as never]; // human pack path
    await scheduleOutcome(e, r0);
    // claim.actor is "w" in rec() — an attestation signed by handle "w"
    // is the paid party attesting itself and must fail independence.
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_dims: ["health"],
        attestation: { did: "did:plc:w", platform: "website", handle: "w",
          proof: "https://nurse.example.org/bind" } } });
    expect(r.ok).toBe(true);
    expect(r.outcome?.status).toBe("failed");
    expect(((r.validation as { failures: string[] }).failures).join(" ")).toMatch(/independence/);
  });

  it("independent attester verifies — outcome market carries capacity context", async () => {
    const e = env();
    const r0 = rec(["health"]);
    r0.bounty!.capacity!.dims = ["C_h" as never];
    await scheduleOutcome(e, r0);
    const r = await submitOutcome(e, "repo/x:1", { ref: "https://x",
      evidence: { flourishing_dims: ["health"], flourishing_deltas: { health: 0.6 },
        attestation: { did: "did:plc:nurse", platform: "website", handle: "nurse.bsky.social",
          proof: "https://nurse.example.org/bind" } } });
    expect(r.outcome?.status).toBe("verified");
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
