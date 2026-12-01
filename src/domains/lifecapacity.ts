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
import { FLOURISHING_DIMS, type FlourishingDim } from "../types";
import { guardedFetch } from "../ssrf";
import { verifyBindProof } from "../identity";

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
    const j = (await r?.json().catch(() => null)) as
      { message?: { title?: string[]; DOI?: string; type?: string; published?: unknown } } | null;
    if (!j?.message?.DOI) {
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
    if (!r || !r.ok) f.push(`resolve: ${ref} unreachable`);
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
    f.push(`resolve: metric endpoint ${m.url.slice(0, 120)} unreachable`);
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
    if (!r?.ok) f.push(`resolve: ${ref.slice(0, 80)} unreachable`);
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

export const lifeCapacityPacks: DomainPack[] = [
  { name: "ecological", evidence_class: "capacity-dimension", display: "Ecological restoration/monitoring (DMRV)", validate: validateEcological },
  { name: "knowledge", evidence_class: "capacity-dimension", display: "Knowledge capacity (DOI/CID/dataset)", validate: validateKnowledge },
  { name: "human", evidence_class: "capacity-dimension", display: "Human flourishing — DID-attested outcomes (all-life frame)", validate: validateHuman },
  { name: "cultural", evidence_class: "capacity-dimension", display: "Cultural capacity — heritage/language/archive artifacts", validate: validateCultural },
];
