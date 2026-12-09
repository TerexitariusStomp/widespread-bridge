// outcome.ts — MORE outcome verification (docs/more-alignment.md Phase 5,
// Stage B/C). DELIVERY PAYS 100% — verified work is never haircut. The
// outcome layer is a protocol-funded bonus + attester-reward pool,
// sourced from our fee take (platformBps / DAO sink), never from the
// claimant or funder. Post-horizon re-verification by watchers (never
// the paid party) unlocks the claimant's outcome bonus and the
// attester's reward; disputes freeze the bonus pending adjudication —
// they cannot claw back delivered payment.
//
// State machine per settled claim:
//   pending → verified | failed | frozen
// Money leg stays ops/contract-side exactly like payout records today —
// this module is the authoritative outcome state + evidence validation.

import type { Env, ReviewRecord } from "./types";
import { validateDomain } from "./domains/index";
import type { MarketRef, ClaimRef } from "./domains/types";

export interface OutcomeState {
  id: string;                    // `${repo}:${seq}`
  repo: string;
  seq: number;
  status: "pending" | "verified" | "failed" | "frozen";
  dims: string[];
  claimant?: string;           // the paid party — never allowed to self-attest
  evidence_plan: {
    measure: string;
    baseline?: string;
    measure_ref?: string;
    evidence_kind?: string;
    attester: string;
    attester_paid_by: string;
    horizon_days: number;
  };
  bonus_bps: number;             // protocol-pool outcome bonus (bps of amount)
  flourishing?: string[];        // declared flourishing subdims (all-life)
  framework?: string;
  least_advantaged_bps?: number; // funder-steered cap in bps (1000–2500)
  /** Machine-checked bonus facts at verify time. */
  bonus?: { effective_bps: number; min_delta: number; survey_only: boolean; measure?: { observed: number; baseline?: number } };
  due_at: number;                // ms epoch — horizon elapsed
  attester?: string;             // who submitted outcome evidence
  evidence?: Record<string, unknown>;
  dispute?: { by: string; reason: string; at: number };
  created_at: number;
  updated_at: number;
}

const key = (id: string) => `outcome:${id}`;

/** Outcome bonus scales with claim size: base 1000 bps (10%), +500 bps
 *  per extra declared dim, cap 2500 bps (25%) — paid by the protocol pool
 *  on verified outcome, never withheld from delivery. True basis points,
 *  matching every other _bps field in the system. */
export function bonusBps(dims: string[]): number {
  return Math.min(2500, 1000 + 500 * Math.max(0, dims.length - 1));
}

/** Non-compensatory bonus: the outcome bonus scales by the LEAST-improved
 *  declared flourishing dim — human gains never compensate non-human harm
 *  (more for all life). Unverified dims count as 0 by construction.
 *  `least_advantaged_bps` lets the funder steer the cap toward whichever
 *  dim ends least-advantaged; survey-only evidence halves it (human_report
 *  is downweighted, never sufficient alone). */
function effectiveBonusBps(
  st: OutcomeState,
  deltas: Record<string, number>,
  surveyOnly: boolean,
): { effective_bps: number; min_delta: number; survey_only: boolean } {
  const minDelta = st.flourishing?.length
    ? Math.min(...st.flourishing.map((d) => deltas[d] ?? 0))
    : 1; // no flourishing dims declared → bonus tracks verdict only
  const cap = st.least_advantaged_bps != null
    ? Math.min(2500, Math.max(1000, st.least_advantaged_bps))
    : st.bonus_bps;
  let effective = Math.round(cap * Math.max(0, Math.min(1, minDelta)));
  if (surveyOnly) effective = Math.min(effective, Math.floor(cap / 2));
  return { effective_bps: effective, min_delta: minDelta, survey_only: surveyOnly };
}

/** Schedule tranche-2 verification for an accepted review. Called from
 *  runReview; no-op for markets without a capacity evidence plan. */
export async function scheduleOutcome(env: Env, record: ReviewRecord): Promise<OutcomeState | null> {
  const plan = record.bounty?.capacity?.evidence_plan;
  const dims = record.bounty?.capacity?.dims ?? [];
  if (!plan || !dims.length) return null;
  const id = `${record.repo}:${record.seq}`;
  const existing = await env.CLAIMS.get<OutcomeState>(key(id), "json");
  if (existing) return existing; // idempotent
  const now = Date.now();
  const st: OutcomeState = {
    id, repo: record.repo, seq: record.seq,
    status: "pending", dims,
    ...(record.claim?.actor ? { claimant: record.claim.actor } : {}),
    evidence_plan: {
      measure: plan.measure,
      ...(plan.baseline ? { baseline: plan.baseline } : {}),
      ...(plan.measure_ref ? { measure_ref: plan.measure_ref } : {}),
      ...(plan.evidence_kind ? { evidence_kind: plan.evidence_kind } : {}),
      attester: plan.attester, attester_paid_by: plan.attester_paid_by,
      horizon_days: plan.horizon_days,
    },
    bonus_bps: bonusBps(dims),
    ...(record.bounty?.capacity?.flourishing?.length ? { flourishing: record.bounty.capacity.flourishing } : {}),
    ...(record.bounty?.capacity?.framework ? { framework: record.bounty.capacity.framework } : {}),
    ...(record.bounty?.capacity?.least_advantaged_bps != null ? { least_advantaged_bps: record.bounty.capacity.least_advantaged_bps } : {}),
    due_at: now + plan.horizon_days * 86_400_000,
    created_at: now, updated_at: now,
  };
  await env.CLAIMS.put(key(id), JSON.stringify(st));
  return st;
}

export async function getOutcome(env: Env, id: string): Promise<OutcomeState | null> {
  return env.CLAIMS.get<OutcomeState>(key(id), "json");
}

/** dim → outcome-validation pack. C_e → ecological, C_k → knowledge;
 *  unmapped dims fall back to the generic platform-url check on the
 *  submitted artifact (structure-level, honest about its limits). */
const DIM_PACK: Record<string, string> = { C_e: "ecological", C_k: "knowledge", C_h: "human", C_c: "cultural" };

export async function submitOutcome(
  env: Env, id: string,
  body: { ref?: string; evidence?: Record<string, unknown>; attester?: string },
): Promise<{ ok: boolean; outcome?: OutcomeState; error?: string; validation?: unknown }> {
  const st = await getOutcome(env, id);
  if (!st) return { ok: false, error: "no outcome scheduled for this claim" };
  if (st.status !== "pending") return { ok: false, error: `outcome already ${st.status}`, outcome: st };
  if (Date.now() < st.due_at) {
    return { ok: false, error: `horizon not elapsed — due ${new Date(st.due_at).toISOString()}`, outcome: st };
  }
  const ref = body.ref ?? String(body.evidence?.url ?? body.evidence?.cid ?? "");
  if (!ref) return { ok: false, error: "outcome evidence needs a ref (url/cid/doi)", outcome: st };

  // The paid party can never attest their own outcome — the original
  // claimant actor must reach the pack or the independence check inertly
  // passes (undefined never equals the attester handle).
  const attester = body.attester ?? "watcher";
  const packName = DIM_PACK[st.dims[0]] ?? "platform-url";
  const market: MarketRef = {
    id: st.id, domain: packName === "platform-url" ? "other" : packName,
    verification: { class: "platform-url" },
    created_at: st.created_at,
    capacity: {
      dims: st.dims as never,
      ...(st.flourishing?.length ? { flourishing: st.flourishing as never } : {}),
    },
  };
  const claim: ClaimRef = {
    ref, evidence: body.evidence ?? {},
    ...(st.claimant ? { actor: st.claimant } : {}),
  };
  const v = await validateDomain(market, claim, env as unknown as Record<string, string | undefined>);

  // measure_ref: the declare-pinned endpoint is fetched at horizon and
  // compared against baseline — the machine leg attestation triggers
  // but can't assert (poisoned or absent endpoints degrade, never forge).
  let measure: { observed: number; baseline?: number } | undefined;
  if (st.evidence_plan.measure_ref) {
    const { guardedFetch } = await import("./ssrf");
    const res = await guardedFetch(st.evidence_plan.measure_ref).catch(() => null);
    const j = res?.ok ? await res.json().catch(() => null) : null;
    const observed = Number((j as Record<string, unknown> | null)?.value ?? (j as Record<string, unknown> | null)?.score ?? j);
    const baseline = st.evidence_plan.baseline != null ? Number(st.evidence_plan.baseline) : undefined;
    if (Number.isFinite(observed)) {
      measure = { observed, ...(Number.isFinite(baseline) ? { baseline } : {}) };
    } else {
      v.failures.push(`measure_ref ${st.evidence_plan.measure_ref.slice(0, 120)} returned no numeric value`);
    }
  }

  // min-subdim bonus — deltas are attester-reported, machine-labeled.
  const deltas = (body.evidence?.flourishing_deltas ?? {}) as Record<string, number>;
  const surveyOnly = body.evidence?.evidence_kind === "survey";
  const bonus = effectiveBonusBps(st,
    Object.fromEntries(Object.entries(deltas).filter(([, x]) => Number.isFinite(x))),
    surveyOnly && !measure && !(body.evidence?.attestation));

  st.status = v.failures.length ? "failed" : "verified";
  st.attester = attester;
  st.bonus = { ...bonus, ...(measure ? { measure } : {}) };
  st.evidence = { ...body.evidence, validation: v, ...(measure ? { measure } : {}) };
  st.updated_at = Date.now();
  await env.CLAIMS.put(key(id), JSON.stringify(st));
  return { ok: true, outcome: st, validation: v };
}

/** Dispute verb (Stage C / P7): a watcher challenges a recorded
 *  contribution — freezes the outcome BONUS pending adjudication.
 *  Delivered payment is already 100% settled and cannot be clawed back
 *  by this path; remedies run through reputation/disqualification. */
export async function disputeOutcome(
  env: Env, id: string, by: string, reason: string,
): Promise<{ ok: boolean; outcome?: OutcomeState; error?: string }> {
  const st = await getOutcome(env, id);
  if (!st) return { ok: false, error: "no outcome scheduled for this claim" };
  if (st.status === "frozen") return { ok: true, outcome: st };
  st.status = "frozen";
  st.dispute = { by, reason: reason.slice(0, 500), at: Date.now() };
  st.updated_at = Date.now();
  await env.CLAIMS.put(key(id), JSON.stringify(st));
  await env.CLAIMS.put(`dispute:${id}`, JSON.stringify(st.dispute));
  return { ok: true, outcome: st };
}

/** Unfreeze after adjudication — trustee/funder resolution path. */
export async function resolveDispute(
  env: Env, id: string, resolution: "verified" | "failed",
): Promise<{ ok: boolean; outcome?: OutcomeState; error?: string }> {
  const st = await getOutcome(env, id);
  if (!st) return { ok: false, error: "no outcome" };
  if (st.status !== "frozen") return { ok: false, error: `outcome is ${st.status}, not frozen` };
  st.status = resolution;
  st.updated_at = Date.now();
  await env.CLAIMS.put(key(id), JSON.stringify(st));
  return { ok: true, outcome: st };
}
