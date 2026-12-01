// human-flourishing domain pack — domain-pack-v1 contract.
// resolve → bind-identity → prove-work → bind-spec.
//
// All-life frame (more for all life): human flourishing dims are one
// measure family (FAI/FI instruments), sitting beside non-human dims
// under the same min-subdim aggregation — no human-over-life weighting.
//
// Contract helpers expected from the host sdk: fetchJson, sha256Hex,
// param. This file is the portable template — the bridge's copy in
// src/domains/lifecapacity.ts is the live implementation.

export interface MarketRef {
  id: string;
  spec?: string;
  domain?: string;
  verification?: { class: string; params?: Record<string, unknown> };
  capacity?: {
    dims: string[];
    flourishing?: string[];
    framework?: string;
    evidence_plan?: { measure: string; baseline?: string; measure_ref?: string };
  };
}
export interface ClaimRef {
  ref: string;
  actor?: string;
  evidence?: Record<string, unknown>;
}
export interface ValidateResult {
  failures: string[];
  evidence: Record<string, unknown>;
}
export type FetchJson = (url: string) => Promise<unknown>;
export type VerifyBind = (input: {
  did: string; platform: string; handle: string; proof: string;
}) => Promise<{ ok: boolean; tier: string; evidence?: Record<string, unknown>; error?: string }>;

const FLOURISHING_DIMS = new Set([
  // human-side (FAI 7-dim / Harvard FI instruments)
  "happiness", "health", "meaning", "character", "relationships",
  "financial", "faith",
  // non-human life — first-class, never compensable by human gains
  "sentient_welfare", "ecological_integrity", "biodiversity", "habitat",
]);

export interface Ctx {
  fetchJson: FetchJson;
  verifyBindProof: VerifyBind;
  param: <T>(o: Record<string, unknown> | undefined, k: string) => T | undefined;
}

/** The four domain-pack checks for a human-flourishing claim. */
export async function validate(
  { market, claim }: { market: MarketRef; claim: ClaimRef },
  ctx: Ctx,
): Promise<ValidateResult> {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const e = (claim.evidence ?? {}) as Record<string, unknown>;

  // 1. resolve: claimed dims ⊆ funder-declared flourishing dims
  const declared = market.capacity?.flourishing ?? [];
  const claimed = Array.isArray(e.flourishing_dims)
    ? (e.flourishing_dims as unknown[]).filter(
        (d): d is string => typeof d === "string" && FLOURISHING_DIMS.has(d))
    : [];
  if (!claimed.length) f.push("resolve: no flourishing_dims claimed");
  const undeclared = claimed.filter((d) => !declared.includes(d));
  if (undeclared.length) f.push(`resolve: dims not declared by funder: ${undeclared.join(",")}`);
  ev.flourishing_dims = claimed;

  // 2. evidence kind: survey is human_report — flagged, downweighted,
  //    never sufficient alone (survey ≠ trace)
  const kind = typeof e.evidence_kind === "string" ? e.evidence_kind : "attestation";
  ev.evidence_kind = kind;
  if (kind === "survey") {
    ev.human_report = true;
    if (!e.attestation && !e.trace_ref) {
      f.push("resolve: survey alone is insufficient — needs trace or attestation");
    }
  }

  // 3. bind-identity: attester DID ≠ claimant, verified via verifyBindProof
  const att = e.attestation as
    { did?: string; platform?: string; handle?: string; proof?: string } | undefined;
  if (!att?.did || !att.platform || !att.handle || !att.proof) {
    f.push("resolve: attestation {did,platform,handle,proof} required");
  } else if (claim.actor && att.handle.toLowerCase() === claim.actor.toLowerCase()) {
    f.push("resolve: attester == claimant — independence requires a distinct DID");
  } else {
    const r = await ctx.verifyBindProof({
      did: att.did, platform: att.platform, handle: att.handle, proof: att.proof,
    }).catch((err) => ({ ok: false, tier: "none", error: String(err) }));
    if (!r.ok) f.push(`resolve: attestation rejected (${r.error ?? "bind proof"})`);
    else ev.attestation = { did: att.did, platform: att.platform, tier: r.tier };
  }

  // 4. metric leg (optional): verification.params.metric = {url,threshold,field?}
  const metric = ctx.param<{ url?: string; threshold?: number; field?: string }>(
    market.verification?.params, "metric");
  if (metric?.url) {
    const j = await ctx.fetchJson(metric.url).catch(() => null) as Record<string, unknown> | null;
    const val = metric.field ? Number(j?.[metric.field])
      : Number(j?.value ?? j?.score ?? j?.result);
    if (!Number.isFinite(val)) {
      f.push("resolve: metric endpoint returned no numeric value");
    } else {
      ev.metric = { url: metric.url, observed: val, threshold: metric.threshold };
      if (metric.threshold != null && val < metric.threshold) {
        f.push(`resolve: metric ${val} below threshold ${metric.threshold}`);
      }
    }
  }

  return {
    failures: f,
    evidence: {
      ...ev,
      capacity_dims: ["C_h"],
      science_refs: ["fai-7dim", "rof-noncompensatory", "survey-not-trace"],
    },
  };
}

export const pack = {
  name: "human",
  evidence_class: "capacity-dimension",
  display: "Human flourishing — DID-attested outcomes (all-life frame)",
  validate,
};
