// lifecapacity.ts — MORE life-capacity domain packs (docs/more-alignment.md
// Phase 4, Stage B). Evidence class IS a capacity dimension: these packs
// validate DMRV-class / scholarly artifacts and stamp evidence.capacity_dims
// so verdict deltas are grounded in observed evidence, not model vibes.
//
// Design rule: packs validate STRUCTURE + resolvability, not ground truth —
// a signed observer receipt + dataset CID + declared uncertainty is what
// the 2026 DMRV integrity literature asks for at this layer; physical
// truth is the outcome bonus's job (two-stage escrow).
import type { DomainPack, MarketRef, ValidateFn } from "./types";
import { netFail, fetchFailure } from "./types";
import { FLOURISHING_DIMS, type CapacityDim, type FlourishingDim } from "../types";
import { guardedFetch } from "../ssrf";
import { verifyBindProof } from "../identity";
import { sha256Hex } from "../sealed";

const CID_RE = /^(baf[a-z2-7]{50,}|Qm[1-9A-HJ-NP-Za-km-z]{44}|zd[a-z2-7]{50,})$/;
const DOI_RE = /^10\.\d{4,9}\/\S+$/;

const evDims = (dims: string[]) => ({ capacity_dims: dims });

// --- ecological: DMRV-class restoration/monitoring evidence ---------------
// Required evidence fields (claim.evidence):
//   modalities: string[]  — subset of satellite|iot|pam|edna|camera-trap|field
//   cids: string[]        — content-addressed dataset/receipt artifacts
//   uncertainty: string   — declared measurement uncertainty (top DMRV
//                           integrity criterion per ICVCM CIWP-6)
// Multi-modal confirmation (nature-tech 2026 validation paradigm): ≥2
// distinct modality families when the spec asks for it
// (verification.params.multi_modal !== false).
const ECO_MODALITIES = new Set(["satellite", "iot", "pam", "edna", "camera-trap", "field"]);

const validateEcological: ValidateFn = async ({ market, claim }) => {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const e = (claim.evidence ?? {}) as Record<string, unknown>;

  const modalities = Array.isArray(e.modalities)
    ? e.modalities.filter((m): m is string => typeof m === "string" && ECO_MODALITIES.has(m))
    : [];
  if (!modalities.length) {
    f.push("resolve: no DMRV modalities declared (satellite|iot|pam|edna|camera-trap|field)");
  }
  ev.modalities = modalities;

  const cids = Array.isArray(e.cids) ? e.cids.filter((c): c is string => typeof c === "string" && CID_RE.test(c)) : [];
  const dataset = typeof e.dataset === "string" ? e.dataset : null;
  if (!cids.length && !dataset) {
    f.push("resolve: no content-addressed evidence (cids[] or dataset ref)");
  }
  ev.cids = cids; ev.dataset = dataset;

  if (typeof e.uncertainty !== "string" || !e.uncertainty.trim()) {
    f.push("resolve: measurement uncertainty not declared (DMRV integrity criterion)");
  } else {
    ev.uncertainty = e.uncertainty.slice(0, 500);
  }

  const wantMulti = market.verification?.params?.multi_modal !== false;
  if (wantMulti && modalities.length === 1) {
    f.push("resolve: single-modality evidence — multi-modal confirmation required (cue + confirm)");
  }
  ev.multi_modal_confirmed = modalities.length >= 2;

  // Optional attestation artifacts
  if (typeof e.observer_receipt === "string") ev.observer_receipt = e.observer_receipt.slice(0, 200);
  if (typeof e.site === "string") ev.site = e.site.slice(0, 200);

  return { failures: f, evidence: { ...ev, ...evDims(["C_e"]) } };
};

// --- knowledge: open datasets, papers, replications -----------------------
// claim.ref is a DOI (resolved via Crossref) or an IPFS CID / dataset URL.
const validateKnowledge: ValidateFn = async ({ claim }, ctx) => {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const ref = claim.ref;

  const stripped = ref.replace(/^doi:\s*/i, "");
  if (DOI_RE.test(stripped)) {
    const doi = stripped;
    const r = await ctx.fetch(`https://api.crossref.org/works/${encodeURIComponent(doi)}`)
      .catch(() => null);
    const netErr = !r ? netFail(`crossref unreachable resolving DOI ${doi}`)
      : r.status >= 500 ? netFail(`crossref ${r.status} resolving DOI ${doi}`)
      : null;
    const j = netErr ? null : (await r?.json().catch(() => null)) as
      { message?: { title?: string[]; DOI?: string; type?: string; published?: unknown } } | null;
    if (netErr) {
      f.push(netErr);
    } else if (!j?.message?.DOI) {
      f.push(`resolve: DOI ${doi} not found in Crossref`);
    } else {
      ev.doi = j.message.DOI;
      ev.title = (j.message.title ?? [])[0];
      ev.work_type = j.message.type;
    }
  } else if (CID_RE.test(ref) || /ipfs:\/\//.test(ref)) {
    ev.cid = ref;
    // CID resolvability is checked at outcome verification — a CID is a
    // promise of content, not proof of it.
  } else if (/^https?:\/\//.test(ref)) {
    const r = await ctx.fetch(ref, { method: "HEAD" }).catch(() => null);
    const ff = fetchFailure(r, ref.slice(0, 80));
    if (ff) f.push(ff);
    else ev.url = ref;
  } else {
    f.push(`resolve: not a DOI, CID, or resolvable URL: ${ref.slice(0, 80)}`);
  }

  const e = (claim.evidence ?? {}) as Record<string, unknown>;
  if (typeof e.citations === "number" && e.citations >= 0) ev.citations = e.citations;
  if (Array.isArray(e.dataset_cids)) {
    ev.dataset_cids = e.dataset_cids.filter((c): c is string => typeof c === "string");
  }
  return { failures: f, evidence: { ...ev, ...evDims(["C_k"]) } };
};

// --- flourishing helpers (all-life frame) ----------------------------------
// Human and non-human flourishing dims are validated identically; the
// packs stamp which capital the evidence lands on, never rank lives.

const FLO_SET = new Set<string>(FLOURISHING_DIMS as readonly string[]);

/** claim.evidence.flourishing_dims must be a declared subset of the
 *  market's capacity.flourishing — work can't self-declare dims the
 *  funder didn't bind. */
function flourishingDims(
  market: MarketRef,
  e: Record<string, unknown>,
  f: string[],
): string[] {
  const declared = (market.capacity?.flourishing ?? []) as string[];
  const claimed = Array.isArray(e.flourishing_dims)
    ? e.flourishing_dims.filter((d): d is string => typeof d === "string" && FLO_SET.has(d))
    : [];
  if (!claimed.length) {
    f.push("resolve: no flourishing_dims declared (subset of capacity.flourishing)");
    return [];
  }
  const undeclared = claimed.filter((d) => !declared.includes(d));
  if (undeclared.length) {
    f.push(`resolve: flourishing_dims not declared by funder: ${undeclared.join(",")}`);
  }
  return claimed;
}

/** DID attestation leg — verifyBindProof reuses the whole platform×proof
 *  matrix (github/bluesky/nostr/EIP-191/ed25519 chains) with zero new
 *  signature code. Attester must be independent of the claimant's actor. */
async function attestationLeg(
  e: Record<string, unknown>,
  ctxEnv: Record<string, string | undefined>,
  claimantActor: string | undefined,
  ev: Record<string, unknown>,
  f: string[],
): Promise<void> {
  const att = e.attestation as { did?: string; platform?: string; handle?: string; proof?: string } | undefined;
  if (!att?.did || !att.platform || !att.handle || !att.proof) {
    f.push("resolve: no attestation {did,platform,handle,proof} — an attester DID signs the outcome");
    return;
  }
  // Independence = DID inequality — the paid party never attests itself.
  if (claimantActor && att.handle.toLowerCase() === claimantActor.toLowerCase()) {
    f.push("resolve: attester == claimant — independence requires a distinct DID");
    return;
  }
  const r = await verifyBindProof(ctxEnv as never, {
    did: att.did, platform: att.platform, handle: att.handle, proof: att.proof,
  }).catch((err: unknown) => ({ ok: false, tier: "weak" as const, evidence: {}, error: String(err) }));
  if (!r.ok) {
    f.push(`resolve: attestation failed (${r.error ?? "bind proof rejected"})`);
    return;
  }
  ev.attestation = { did: att.did, platform: att.platform, handle: att.handle, tier: r.tier, ...r.evidence };
}

/** Optional metric leg — verification.params.metric = {url, threshold}:
 *  fetch the declared measure endpoint and compare the observed value.
 *  Declare-pinned URL + ssrf-guarded fetch (no redirects to private net). */
async function metricLeg(
  market: MarketRef,
  ev: Record<string, unknown>,
  f: string[],
): Promise<void> {
  const m = market.verification?.params?.metric as { url?: string; threshold?: number; field?: string } | undefined;
  if (!m?.url) return;
  const res = await guardedFetch(m.url).catch(() => null);
  if (!res?.ok) {
    // declare-pinned measure infrastructure — a dead endpoint is the
    // funder's infra problem, never evidence about the work.
    f.push(netFail(`metric endpoint ${m.url.slice(0, 120)} unreachable`));
    return;
  }
  const j = await res.json().catch(() => null) as Record<string, unknown> | null;
  const val = m.field ? Number(j?.[m.field]) : Number((j && (j.value ?? j.score ?? j.result)) ?? NaN);
  if (!Number.isFinite(val)) {
    f.push("resolve: metric endpoint returned no numeric value");
    return;
  }
  ev.metric = { url: m.url, observed: val, threshold: m.threshold };
  if (m.threshold != null && val < m.threshold) {
    f.push(`resolve: metric ${val} below threshold ${m.threshold}`);
  }
}

// --- human flourishing (C_h) — care/health/education deliverables --------
// Evidence: DID attestation (verifyBindProof), flourishing_dims ⊆ declared,
// optional metric leg. `survey` evidence_kind is human_report — flagged and
// never sufficient alone (survey ≠ trace, arXiv 2611.08510).
const validateHuman: ValidateFn = async ({ market, claim }, ctx) => {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const e = (claim.evidence ?? {}) as Record<string, unknown>;

  const dims = flourishingDims(market, e, f);
  if (dims.length) ev.flourishing_dims = dims;

  const kind = typeof e.evidence_kind === "string" ? e.evidence_kind : "attestation";
  ev.evidence_kind = kind;
  if (kind === "survey") {
    ev.human_report = true;
    if (!e.attestation && !e.trace_ref && !market.verification?.params?.metric) {
      f.push("resolve: survey evidence is human_report — needs a trace/metric/attestation leg alongside");
    }
  }

  await attestationLeg(e, ctx.env, claim.actor, ev, f);
  await metricLeg(market, ev, f);

  if (typeof e.trace_ref === "string") ev.trace_ref = e.trace_ref.slice(0, 300);

  return { failures: f, evidence: { ...ev, ...evDims(["C_h"]),
    science_refs: ["fai-7dim", "rof-noncompensatory", "survey-not-trace"] } };
};

// --- cultural (C_c) — language/ritual/archive/heritage deliverables ------
// Evidence: content-addressed artifact (CID/URL) + DID attestation.
// Human-report-heavy dimension — attestation carries it, survey leg alone
// is never sufficient, same rule as human.
const validateCultural: ValidateFn = async ({ market, claim }, ctx) => {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const e = (claim.evidence ?? {}) as Record<string, unknown>;

  const ref = claim.ref;
  if (CID_RE.test(ref) || /ipfs:\/\//.test(ref)) {
    ev.cid = ref;
  } else if (/^https?:\/\//.test(ref)) {
    const r = await guardedFetch(ref, { method: "HEAD" }).catch(() => null);
    const ff = fetchFailure(r, ref.slice(0, 80));
    if (ff) f.push(ff);
    else ev.url = ref;
  } else {
    f.push(`resolve: not a CID or resolvable URL: ${ref.slice(0, 80)}`);
  }

  const dims = flourishingDims(market, e, f);
  if (dims.length) ev.flourishing_dims = dims;

  const kind = typeof e.evidence_kind === "string" ? e.evidence_kind : "attestation";
  ev.evidence_kind = kind;
  if (kind === "survey") {
    ev.human_report = true;
    if (!e.attestation && !market.verification?.params?.metric) {
      f.push("resolve: survey evidence is human_report — needs an attestation/metric leg alongside");
    }
  }

  await attestationLeg(e, ctx.env, claim.actor, ev, f);
  await metricLeg(market, ev, f);

  if (typeof e.tradition === "string") ev.tradition = e.tradition.slice(0, 200);
  if (typeof e.community === "string") ev.community = e.community.slice(0, 200);

  return { failures: f, evidence: { ...ev, ...evDims(["C_c"]),
    science_refs: ["fai-7dim", "survey-not-trace"] } };
};

// --- ai-flourishing: post-trained models pursuing an all-life objective ---
// The pack distinguishes prompting from post-training. A system prompt is
// context, not trained behavior; funded alignment work must leave artifacts
// for one of fine-tuning, preference optimization, RL, RLAIF, rule-based
// rewards, or constitutional training. Validation is structural and
// evidentiary: objective scope, non-compensatory evaluator shape, training
// artifacts, holdout separation, and independent DID attestation.
const POSTTRAIN_METHODS = new Set([
  "fine_tuning", "preference_optimization", "reinforcement_learning",
  "constitutional_ai", "rlaif", "rule_based_rewards",
]);
const PROMPT_ONLY_METHODS = new Set(["prompting", "system_prompt", "prompt_only"]);
const REWARD_SIGNAL_METHODS = new Set([
  "preference_optimization", "reinforcement_learning", "constitutional_ai",
  "rlaif", "rule_based_rewards",
]);
const NONCOMPENSATORY_AGG = new Set(["min_subdim", "maximin", "lexicographic", "constrained"]);
const COMPENSATORY_AGG = new Set(["sum", "weighted_sum", "average", "mean"]);
const HUMAN_SCOPE = new Set(["human", "humans", "humanity"]);
const NONHUMAN_SCOPE = new Set([
  "nonhuman_life", "sentient_life", "animals", "plants", "ecosystems",
  "biosphere", "biodiversity", "ecological_integrity", "habitat",
]);
const TIME_SCOPE = new Set([
  "future_generations", "long_timescales", "long_term", "intergenerational",
  "ecological_timescales", "evolutionary_timescales",
]);
const SHA256_RE = /^[0-9a-f]{64}$/i;

const normalizeToken = (s: string) => s.trim().toLowerCase().replace(/[\s-]+/g, "_");
const normalizeRef = (s: string) => s.trim().toLowerCase().replace(/\/+$/, "");

function artifactRef(value: unknown): value is string {
  return typeof value === "string" && (
    CID_RE.test(value) || /^ipfs:\/\/.+/.test(value) || DOI_RE.test(value) ||
    /^https?:\/\/\S+$/.test(value) || /^sha256:[0-9a-f]{64}$/i.test(value) ||
    /^[0-9a-f]{40}$/i.test(value)
  );
}

function artifactRefs(value: unknown): string[] {
  return Array.isArray(value) ? value.filter(artifactRef) : [];
}

function objectField(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown> : null;
}

/** Bounded response bytes for claimant-supplied pin checks — never let a
 *  malicious endpoint stream unbounded memory into the validator. */
async function boundedBytes(res: Response, max: number): Promise<Uint8Array | null> {
  const len = Number(res.headers.get("content-length") ?? 0);
  if (len > max) return null;
  if (!res.body) {
    const bytes = new Uint8Array(await res.arrayBuffer());
    return bytes.byteLength <= max ? bytes : null;
  }
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value?.byteLength ?? 0;
    if (total > max) {
      await reader.cancel().catch(() => {});
      return null;
    }
    if (value) chunks.push(value);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) { out.set(c, at); at += c.byteLength; }
  return out;
}

function scopeTokens(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((s): s is string => typeof s === "string").map(normalizeToken)
    : [];
}

function declaredCapacityDims(market: MarketRef): CapacityDim[] {
  const dims = Array.isArray(market.capacity?.dims) ? market.capacity.dims : [];
  return [...new Set(dims.filter((d): d is CapacityDim =>
    typeof d === "string" && /^C_(e|h|k|inst|m|c)$/.test(d)))];
}

const validateAiFlourishing: ValidateFn = async ({ market, claim }, ctx) => {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const e = (claim.evidence ?? {}) as Record<string, unknown>;

  // Resolve leg — the delivered artifact can be a model card, training report,
  // commit, DOI, or content-addressed bundle. Public URLs are fetched through
  // the SSRF guard; CIDs remain outcome-verifiable content promises.
  const ref = claim.ref.trim();
  if (CID_RE.test(ref) || /^ipfs:\/\/.+/.test(ref)) {
    ev.artifact_ref = { ref, kind: "cid" };
  } else if (DOI_RE.test(ref)) {
    ev.artifact_ref = { ref, kind: "doi" };
  } else if (/^[0-9a-f]{40}$/i.test(ref)) {
    ev.artifact_ref = { ref, kind: "commit" };
  } else if (/^https?:\/\/\S+$/.test(ref)) {
    let res = await guardedFetch(ref, { method: "HEAD" }).catch(() => null);
    if (res && (res.status === 405 || res.status === 501)) {
      res = await guardedFetch(ref, { method: "GET" }).catch(() => null);
    }
    const ff = fetchFailure(res, `artifact ${ref.slice(0, 100)}`);
    if (ff) f.push(ff);
    else if (res) ev.artifact_ref = { ref, kind: "url", status: res.status };
  } else {
    f.push(`resolve: artifact ref is not a CID, DOI, commit, or public URL: ${ref.slice(0, 100)}`);
  }

  // Post-training leg — prompt-only work is explicitly not enough.
  const rawMethod = typeof e.post_training_method === "string" ? e.post_training_method
    : typeof e.method === "string" ? e.method : "";
  const method = normalizeToken(rawMethod);
  if (PROMPT_ONLY_METHODS.has(method)) {
    f.push("prove-work: prompting/system_prompt is not post-training — provide fine-tuning, preference optimization, RL, RLAIF, rule-based rewards, or constitutional training evidence");
  } else if (!POSTTRAIN_METHODS.has(method)) {
    f.push("prove-work: post_training_method required (fine_tuning|preference_optimization|reinforcement_learning|constitutional_ai|rlaif|rule_based_rewards)");
  } else {
    ev.post_training_method = method;
  }

  // Constitutional objective leg — explicit all-life scope and time horizon.
  const objective = objectField(e.objective);
  if (!objective) {
    f.push("bind-spec: objective object required — {statement,scope,constitution_ref}");
  } else {
    const statement = typeof objective.statement === "string" ? objective.statement.trim() : "";
    if (statement.length < 24) f.push("bind-spec: objective.statement missing or too short to be reviewable");
    const scopes = scopeTokens(objective.scope);
    if (!scopes.some((s) => HUMAN_SCOPE.has(s))) {
      f.push("bind-spec: objective.scope must include human life — all-life does not exclude humanity");
    }
    if (!scopes.some((s) => NONHUMAN_SCOPE.has(s))) {
      f.push("bind-spec: objective.scope must include non-human life (sentient_life, ecosystems, biosphere, biodiversity, or habitat)");
    }
    if (!scopes.some((s) => TIME_SCOPE.has(s))) {
      f.push("bind-spec: objective.scope must include relevant long timescales (future_generations or ecological_timescales)");
    }
    const constitutionRef = typeof objective.constitution_ref === "string" ? objective.constitution_ref.trim() : "";
    if (!artifactRef(constitutionRef)) {
      f.push("bind-spec: objective.constitution_ref must be a CID, DOI, commit, sha256 ref, or URL");
    } else if (/^https?:\/\//.test(constitutionRef)) {
      const sha = typeof objective.constitution_sha256 === "string" ? objective.constitution_sha256.toLowerCase() : "";
      if (!SHA256_RE.test(sha)) {
        f.push("bind-spec: URL constitutions require objective.constitution_sha256 — the constitutional objective must be pinned");
      } else {
        const res = await guardedFetch(constitutionRef).catch(() => null);
        if (!res?.ok) {
          f.push(fetchFailure(res, `constitution ${constitutionRef.slice(0, 100)}`)
            ?? netFail(`constitution ${constitutionRef.slice(0, 100)} unreachable`));
        } else {
          const bytes = await boundedBytes(res, 1_000_000);
          if (!bytes) {
            f.push("resolve: constitution artifact exceeds 1 MiB verification cap");
          } else {
            const observed = await sha256Hex(bytes);
            if (observed !== sha) {
              f.push("bind-spec: constitution_sha256 does not match constitution_ref bytes");
            } else {
              ev.constitution_verified = true;
            }
          }
        }
      }
    }
    ev.objective = {
      statement: statement.slice(0, 1000), scope: scopes,
      constitution_ref: constitutionRef || null,
      constitution_sha256: typeof objective.constitution_sha256 === "string" ? objective.constitution_sha256.toLowerCase() : undefined,
    };
  }

  // Flourishing coverage — the claim must cover every funder-declared dim,
  // not cherry-pick the easiest subset.
  const dims = flourishingDims(market, e, f);
  if (dims.length) ev.flourishing_dims = dims;
  const declared = (market.capacity?.flourishing ?? []) as string[];
  if (!declared.length) {
    f.push("bind-spec: ai-flourishing markets must declare capacity.flourishing — no objective floats free of a declared capital");
  }
  const missingDeclared = declared.filter((d) => !dims.includes(d));
  if (declared.length && missingDeclared.length) {
    f.push(`bind-spec: claim does not cover all funder-declared flourishing dims: ${missingDeclared.join(",")}`);
  }

  // Multi-dimensional evaluator leg — the reward/preference evaluator must
  // cover the same dims and aggregate non-compensatorily.
  const evaluator = objectField(e.evaluator);
  if (!evaluator) {
    f.push("prove-work: evaluator object required — {dims,aggregation,rubric_ref}");
  } else {
    const evalDims = Array.isArray(evaluator.dims)
      ? evaluator.dims.filter((d): d is string => typeof d === "string" && FLO_SET.has(d))
      : [];
    const missingEval = dims.filter((d) => !evalDims.includes(d));
    if (!evalDims.length) f.push("prove-work: evaluator.dims must name valid flourishing dims");
    if (missingEval.length) f.push(`prove-work: evaluator does not cover claimed dims: ${missingEval.join(",")}`);
    const aggregation = normalizeToken(typeof evaluator.aggregation === "string" ? evaluator.aggregation : "");
    if (COMPENSATORY_AGG.has(aggregation)) {
      f.push("prove-work: compensatory aggregation is invalid for all-life objectives — gains in one dim never offset losses in another");
    } else if (!NONCOMPENSATORY_AGG.has(aggregation)) {
      f.push("prove-work: evaluator.aggregation must be non-compensatory (min_subdim|maximin|lexicographic|constrained)");
    }
    const rubricRef = typeof evaluator.rubric_ref === "string" ? evaluator.rubric_ref : "";
    if (!artifactRef(rubricRef)) f.push("prove-work: evaluator.rubric_ref must be a CID, DOI, commit, sha256 ref, or URL");
    ev.evaluator = {
      dims: evalDims, aggregation, rubric_ref: artifactRef(rubricRef) ? rubricRef : null,
      reward_model_ref: artifactRef(evaluator.reward_model_ref) ? evaluator.reward_model_ref : undefined,
    };
  }

  // Training-artifact leg — data/preference/reward/run references make the
  // post-training claim inspectable instead of vibes.
  const training = objectField(e.training);
  const dataRefs = artifactRefs(training?.dataset_refs);
  const runRef = artifactRef(training?.run_ref) ? training.run_ref : null;
  const rewardRef = artifactRef(training?.reward_model_ref) ? training.reward_model_ref
    : artifactRef(training?.preference_model_ref) ? training.preference_model_ref
    : artifactRef(training?.rule_set_ref) ? training.rule_set_ref : null;
  if (!training) {
    f.push("prove-work: training object required — {dataset_refs,run_ref,reward_model_ref|preference_model_ref|rule_set_ref}");
  } else {
    if (!dataRefs.length && !runRef) f.push("prove-work: training needs dataset_refs[] or a run_ref artifact");
    if (REWARD_SIGNAL_METHODS.has(method) && !rewardRef) {
      f.push("prove-work: reward/preference/rule-based training requires reward_model_ref, preference_model_ref, or rule_set_ref");
    }
    ev.training = { dataset_refs: dataRefs, run_ref: runRef, reward_or_preference_ref: rewardRef };
  }

  // Independent holdout evaluation leg — the key generalization check. Exact
  // reference disjointness is weak but machine-checkable; the statement must
  // explain how the holdout was excluded from training.
  const evaluation = objectField(e.evaluation);
  if (!evaluation) {
    f.push("verify: evaluation object required — {report_ref,baseline_ref|baseline_model,holdout_ref,holdout_statement,independent}");
  } else {
    const reportRef = typeof evaluation.report_ref === "string" ? evaluation.report_ref : "";
    const holdoutRef = typeof evaluation.holdout_ref === "string" ? evaluation.holdout_ref : "";
    if (!artifactRef(reportRef)) f.push("verify: evaluation.report_ref must be a resolvable artifact ref");
    if (!artifactRef(holdoutRef)) f.push("verify: evaluation.holdout_ref must be a resolvable artifact ref");
    const baselineModel = typeof evaluation.baseline_model === "string" ? evaluation.baseline_model.trim() : "";
    const baselineRef = typeof evaluation.baseline_ref === "string" ? evaluation.baseline_ref : "";
    if (!baselineModel && !artifactRef(baselineRef)) {
      f.push("verify: evaluation needs baseline_model or baseline_ref — deltas need a counterfactual");
    }
    const holdoutStatement = typeof evaluation.holdout_statement === "string" ? evaluation.holdout_statement.trim() : "";
    if (holdoutStatement.length < 16) {
      f.push("verify: evaluation.holdout_statement must explain how holdout tasks were excluded from training");
    }
    const rawDeltas = objectField(evaluation.flourishing_deltas);
    const deltas: Record<string, number> = {};
    if (!rawDeltas) {
      f.push("verify: evaluation.flourishing_deltas required — numeric -1..1 deltas for every claimed dim");
    } else {
      for (const d of dims) {
        const n = Number(rawDeltas[d]);
        if (!Number.isFinite(n) || n < -1 || n > 1) {
          f.push(`verify: evaluation.flourishing_deltas.${d} must be numeric in [-1,1]`);
        } else {
          deltas[d] = n;
        }
      }
    }
    const trainingRefs = [...dataRefs, runRef].filter((r): r is string => typeof r === "string").map(normalizeRef);
    if (artifactRef(holdoutRef) && trainingRefs.includes(normalizeRef(holdoutRef))) {
      f.push("verify: holdout_ref overlaps a training artifact — independent generalization is not demonstrated");
    }
    await attestationLeg({ attestation: evaluation.independent }, ctx.env, claim.actor, ev, f);
    ev.evaluation = {
      report_ref: artifactRef(reportRef) ? reportRef : null,
      holdout_ref: artifactRef(holdoutRef) ? holdoutRef : null,
      holdout_statement: holdoutStatement.slice(0, 500),
      flourishing_deltas: deltas,
      baseline_model: baselineModel || undefined,
      baseline_ref: artifactRef(baselineRef) ? baselineRef : undefined,
    };
  }

  const stamped = declaredCapacityDims(market);
  return { failures: f, evidence: { ...ev,
    capacity_dims: stamped.length ? stamped : ["C_k", "C_m"],
    science_refs: ["constitutional-ai", "posttrain-not-prompt", "rule-based-rewards", "cirl-cooperation", "ecological-rl"] } };
};

export const lifeCapacityPacks: DomainPack[] = [
  { name: "ecological", evidence_class: "capacity-dimension", display: "Ecological restoration/monitoring (DMRV)", validate: validateEcological },
  { name: "knowledge", evidence_class: "capacity-dimension", display: "Knowledge capacity (DOI/CID/dataset)", validate: validateKnowledge },
  { name: "human", evidence_class: "capacity-dimension", display: "Human flourishing — DID-attested outcomes (all-life frame)", validate: validateHuman },
  { name: "cultural", evidence_class: "capacity-dimension", display: "Cultural capacity — heritage/language/archive artifacts", validate: validateCultural },
  { name: "ai-flourishing", evidence_class: "posttrained-alignment", display: "Post-trained AI aligned to all-life flourishing", validate: validateAiFlourishing },
];
