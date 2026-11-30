// contributory.ts — contributory-value domain pack (Bauwens contributory
// accounting applied to the market surface): value measured as verified
// contributions to a commons, not exchange value. A claim earns when it
// delivers an openly-licensed artifact a named commons can actually use —
// code, docs, data, tooling, care work, governance labor.
//
// Design rule inherited from lifecapacity packs: validate STRUCTURE +
// resolvability + commons-orientation, not ground truth. Recognition by
// peers is evidence, not the gate — the gate is that the contribution is
// real, referenced, and licensed INTO the commons.
//
// Required claim.evidence fields:
//   commons: string         — the named commons/community the work feeds
//   license: string         — SPDX id or CC-* / public-domain / unlicense;
//                             the commons-orientation check (proprietary
//                             artifacts aren't contributory value)
//   contributions: [{type, ref}]
//       type: code|docs|data|infra|care|governance|ecological
//       ref:  commit sha (40-hex), CID, or https URL the verifier can
//             resolve at outcome-check time
// Optional:
//   recognition: {attester, sig|url} — peer/community attestation of the
//     contribution (contributory accounting's peer-validation leg);
//   capacity_dims override via market.verification.params.dims
import type { DomainPack, ValidateFn } from "./types";
import type { CapacityDim } from "../types";

const SHA_RE = /^[0-9a-f]{40}$/;
const CID_RE = /^(baf[a-z2-7]{50,}|Qm[1-9A-HJ-NP-Za-km-z]{44}|zd[a-z2-7]{50,}|ipfs:\/\/.+)$/;
const OPEN_LICENSE_RE = /^(mit|apache-2\.0|bsd-[23]-clause|isc|mpl-2\.0|lgpl-[23]\.\d|gpl-[23]\.\d|agpl-3\.\d|cc0|cc-?by(-sa|-nc|-nd|-nc-sa|-nc-nd)?(-4\.0)?|unlicense|public[- ]domain|epl-2\.0|eupl-1\.2|artistic-2\.0|zlib|wtfpl)$/i;

const CONTRIBUTION_TYPES = new Set([
  "code", "docs", "data", "infra", "care", "governance", "ecological",
]);

/** contribution type → capacity dim it produces. */
const TYPE_TO_DIM: Record<string, CapacityDim> = {
  code: "C_k", docs: "C_k", data: "C_k",
  infra: "C_m",
  care: "C_h",
  governance: "C_inst",
  ecological: "C_e",
};

const validateContributory: ValidateFn = async ({ market, claim }) => {
  const ev: Record<string, unknown> = {};
  const f: string[] = [];
  const e = (claim.evidence ?? {}) as Record<string, unknown>;

  // 1. Named commons — contributory value is always value FOR something.
  const commons = typeof e.commons === "string" && e.commons.trim()
    ? e.commons.trim().slice(0, 200) : null;
  if (!commons) f.push("resolve: no commons declared — contributory value is value FOR a commons");
  ev.commons = commons;

  // 2. Open license — the commons-orientation check.
  const license = typeof e.license === "string" && OPEN_LICENSE_RE.test(e.license.trim())
    ? e.license.trim() : null;
  if (!license) {
    f.push("resolve: no open license — contributions to a commons must be licensed INTO it (SPDX/CC)");
  }
  ev.license = license;

  // 3. Typed + referenced contributions — referenced, not self-reported.
  const raw = Array.isArray(e.contributions) ? e.contributions : [];
  const contributions = raw
    .filter((c): c is Record<string, unknown> => typeof c === "object" && c !== null)
    .map((c) => ({
      type: typeof c.type === "string" ? c.type : "",
      ref: typeof c.ref === "string" ? c.ref : "",
    }))
    .filter((c) => CONTRIBUTION_TYPES.has(c.type));
  if (!contributions.length) {
    f.push("resolve: no typed contributions (code|docs|data|infra|care|governance|ecological)");
  }
  const resolved: typeof contributions = [];
  for (const c of contributions) {
    const ok = SHA_RE.test(c.ref) || CID_RE.test(c.ref) || /^https?:\/\//.test(c.ref);
    if (!ok) f.push(`resolve: ${c.type} contribution unreferenced (need sha/CID/URL)`);
    else resolved.push(c);
  }
  ev.contributions = resolved;
  ev.contribution_count = resolved.length;

  // 4. Peer recognition — optional attest leg (contributory accounting's
  //    community-validation counterpart; recorded, not required).
  const rec = e.recognition;
  if (typeof rec === "object" && rec !== null) {
    const r = rec as Record<string, unknown>;
    ev.recognition = {
      attester: typeof r.attester === "string" ? r.attester.slice(0, 200) : null,
      sig: typeof r.sig === "string" ? r.sig.slice(0, 300) : null,
      url: typeof r.url === "string" && /^https?:\/\//.test(r.url) ? r.url : null,
    };
  }

  // 5. Capacity dims — market-declared params win; else derive from the
  //    contribution types actually delivered.
  const params = (market.verification?.params ?? {}) as Record<string, unknown>;
  const declared = Array.isArray(params.dims)
    ? params.dims.filter((d): d is CapacityDim =>
        typeof d === "string" && /^C_(e|h|k|inst|m)$/.test(d))
    : [];
  const derived = [...new Set(resolved.map((c) => TYPE_TO_DIM[c.type]))];
  const dims = declared.length ? declared : derived;
  if (!dims.length) f.push("resolve: no capacity dims derivable from contributions");

  return { failures: f, evidence: { ...ev, capacity_dims: dims } };
};

export const contributoryPacks: DomainPack[] = [
  {
    name: "contributory-value",
    evidence_class: "commons-contribution",
    display: "Contributory value — open-licensed work for a named commons",
    validate: validateContributory,
  },
];
