// atproto-record + ml-replication domain packs.
// Canonical source: widespread-protocol/domains/{atproto-record,ml-replication}
// (conformance-tested there against spec/domain-pack-v1). These are the bridge
// vendored copies — same logic, bridge helper types. If they drift, the
// protocol repo is authoritative.

import type { DomainPack, ValidateResult, MarketRef, ClaimRef } from "./types";

type Ctx = { env: Record<string, string | undefined>; fetch: typeof fetch };

const B58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

function b58decode(s: string): Uint8Array {
  let num = 0n;
  for (const ch of s) {
    const i = B58.indexOf(ch);
    if (i < 0) throw new Error("bad base58 char");
    num = num * 58n + BigInt(i);
  }
  let hex = num.toString(16);
  if (hex.length % 2) hex = "0" + hex;
  const bytes = new Uint8Array(hex.length / 2);
  for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  let zeros = 0;
  while (zeros < s.length && s[zeros] === "1") zeros++;
  const out = new Uint8Array(zeros + bytes.length);
  out.set(bytes, zeros);
  return out;
}

function didKeyPubkey(did: string): Uint8Array | null {
  if (!did.startsWith("did:key:z")) return null;
  try {
    const raw = b58decode(did.slice("did:key:z".length));
    if (raw.length === 34 && raw[0] === 0xed && raw[1] === 0x01) return raw.slice(2);
    return null;
  } catch {
    return null;
  }
}

function pae(payloadType: string, payload: Uint8Array): Uint8Array {
  const enc = new TextEncoder();
  const pt = enc.encode(payloadType);
  const head = enc.encode(`DSSEv1 ${pt.length} ${payloadType} ${payload.length} `);
  const out = new Uint8Array(head.length + payload.length);
  out.set(head, 0);
  out.set(payload, head.length);
  return out;
}

function hexBytes(hex: string): Uint8Array | null {
  if (!/^[0-9a-fA-F]+$/.test(hex) || hex.length % 2) return null;
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

async function sha256Hex(s: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

async function fetchJson<T>(ctx: Ctx, url: string): Promise<{ data: T | null; error?: string }> {
  try {
    const res = await ctx.fetch(url, { signal: AbortSignal.timeout(20_000) });
    if (!res.ok) return { data: null, error: `http ${res.status} for ${url}` };
    return { data: (await res.json()) as T };
  } catch (e) {
    return { data: null, error: `fetch failed for ${url}: ${e instanceof Error ? e.message : String(e)}` };
  }
}

async function verifyDsse(env: Record<string, unknown>): Promise<{ ok: boolean; keyid?: string; error?: string }> {
  const sigs = env["signatures"];
  if (!Array.isArray(sigs) || sigs.length === 0) return { ok: false, error: "no signatures" };
  const sig0 = sigs[0] as Record<string, unknown>;
  const keyid = String(sig0["keyid"] ?? "");
  const payloadType = String(env["payloadType"] ?? "");
  let payload: Uint8Array;
  try {
    payload = Uint8Array.from(atob(String(env["payload"] ?? "")), (c) => c.charCodeAt(0));
  } catch {
    return { ok: false, keyid, error: "payload is not valid base64" };
  }
  const pub = didKeyPubkey(keyid);
  if (!pub) return { ok: false, keyid, error: "keyid is not a resolvable did:key ed25519" };
  let sigBytes = hexBytes(String(sig0["sig"] ?? ""));
  if (!sigBytes) {
    try {
      sigBytes = Uint8Array.from(atob(String(sig0["sig"] ?? "")), (c) => c.charCodeAt(0));
    } catch { /* fall through */ }
  }
  if (!sigBytes || sigBytes.length !== 64) return { ok: false, keyid, error: "sig is not 64 bytes (hex or base64)" };
  try {
    const key = await crypto.subtle.importKey("raw", pub as BufferSource, { name: "Ed25519" }, false, ["verify"]);
    const ok = await crypto.subtle.verify("Ed25519", key, sigBytes as BufferSource, pae(payloadType, payload) as BufferSource);
    return ok ? { ok, keyid } : { ok: false, keyid, error: "signature does not verify" };
  } catch (e) {
    return { ok: false, keyid, error: `ed25519 verify error: ${e instanceof Error ? e.message : String(e)}` };
  }
}

interface DidDoc {
  service?: Array<{ id?: string; type?: string; serviceEndpoint?: string }>;
}

async function validateAtprotoRecord(
  input: { market: MarketRef; claim: ClaimRef }, ctx: Ctx,
): Promise<ValidateResult> {
  const failures: string[] = [];
  const evidence: Record<string, unknown> = { ...(input.claim.evidence ?? {}) };
  const m = /^at:\/\/([^/]+)\/([^/]+)\/([^/]+)$/.exec(input.claim.ref);
  if (!m) return { failures: [`ref is not at://<did>/<collection>/<rkey>: ${input.claim.ref}`], evidence };
  const [, did, collection, rkey] = m;
  evidence.did = did; evidence.collection = collection; evidence.rkey = rkey;

  let didUrl: string;
  if (did.startsWith("did:web:")) {
    const domain = did.slice("did:web:".length);
    if (domain.includes(":")) return { failures: [`did:web with path segments not supported: ${did}`], evidence };
    didUrl = `https://${domain}/.well-known/did.json`;
  } else if (did.startsWith("did:plc:")) {
    didUrl = `https://plc.directory/${did}`;
  } else {
    return { failures: [`did method not resolvable by this pack (web|plc): ${did}`], evidence };
  }

  const docRes = await fetchJson<DidDoc>(ctx, didUrl);
  if (docRes.error || !docRes.data) return { failures: [`DID document not resolvable: ${docRes.error ?? "empty"}`], evidence };
  const svc = (docRes.data.service ?? []).find((s) => s.type === "AtprotoPersonalDataServer" || (s.id ?? "").endsWith("#atproto_pds"));
  if (!svc?.serviceEndpoint) return { failures: ["DID document names no AtprotoPersonalDataServer"], evidence };
  evidence.pds = svc.serviceEndpoint;

  const recUrl = `${svc.serviceEndpoint.replace(/\/$/, "")}/xrpc/com.atproto.repo.getRecord?repo=${encodeURIComponent(did)}&collection=${encodeURIComponent(collection)}&rkey=${encodeURIComponent(rkey)}`;
  const recRes = await fetchJson<{ uri?: string; cid?: string; value?: unknown }>(ctx, recUrl);
  if (recRes.error || !recRes.data?.value) return { failures: [`record not resolvable at PDS: ${recRes.error ?? "no value"}`], evidence };
  const rec = recRes.data;
  if (rec.uri && rec.uri !== input.claim.ref) failures.push(`record uri mismatch: served ${rec.uri}, claimed ${input.claim.ref}`);
  evidence.cid = rec.cid ?? null;
  evidence.record_sha256 = `sha256:${await sha256Hex(JSON.stringify(rec.value))}`;

  if (input.claim.actor && input.claim.actor !== did) {
    failures.push(`actor mismatch: record repo is ${did}, claimed ${input.claim.actor}`);
  }

  const value = rec.value as Record<string, unknown>;
  const env = (value["envelope"] ?? (value["payloadType"] ? value : null)) as Record<string, unknown> | null;
  const params = input.market.verification?.params ?? {};
  if (env && typeof env === "object" && env["payloadType"]) {
    const v = await verifyDsse(env);
    evidence.sig_keyid = v.keyid ?? null;
    evidence.sig_verified = v.ok;
    evidence.payload_type = env["payloadType"];
    if (!v.ok) failures.push(`embedded envelope: ${v.error}`);
    if (v.ok && v.keyid && v.keyid !== did && params["require_self_signed"]) {
      failures.push(`envelope signer ${v.keyid} is not the record author ${did}`);
    }
  } else if (params["require_signature"] !== false) {
    evidence.sig_verified = false;
    failures.push("record carries no verifiable DSSE envelope (set require_signature:false for plain records)");
  }

  if (params["payload_type"] && evidence.payload_type !== params["payload_type"]) {
    failures.push(`payloadType mismatch: want ${String(params["payload_type"])}, got ${String(evidence.payload_type ?? "none")}`);
  }
  if (params["collection"] && collection !== params["collection"]) {
    failures.push(`collection mismatch: want ${String(params["collection"])}, got ${collection}`);
  }
  return { failures, evidence };
}

const OUTCOMES = new Set(["confirmed", "mixed", "failed", "inapplicable"]);
const SHA256_RE = /^sha256:[0-9a-f]{64}$/;

function isPinnedRevision(v: unknown): boolean {
  if (typeof v !== "string" || !v) return false;
  return SHA256_RE.test(v) || /^[0-9a-f]{40,64}$/.test(v);
}

// The load-bearing rule: verification NEVER gates on outcome direction. A market
// paying only for confirmation corrupts the science it funds. Process completeness
// is what validates; confirmatory_result is reported, and all four outcomes pass.
async function validateMlReplication(
  input: { market: MarketRef; claim: ClaimRef }, _ctx: Ctx,
): Promise<ValidateResult> {
  const failures: string[] = [];
  const evidence: Record<string, unknown> = { ...(input.claim.evidence ?? {}) };
  const manifest = String(evidence["run_manifest"] ?? "");
  if (!SHA256_RE.test(manifest)) {
    failures.push("evidence.run_manifest must be sha256:<64 hex> of the artifact-manifest payload");
  }

  const params = input.market.verification?.params ?? {};
  if (params["require_independent"]) {
    const original = String(evidence["original_authors"] ?? "");
    if (original && input.claim.actor && original.split(/[,\s]+/).includes(input.claim.actor)) {
      failures.push(`replicator ${input.claim.actor} is among the original authors — not independent`);
    }
  }

  const revisions = (evidence["revisions"] ?? {}) as Record<string, unknown>;
  const pinned: string[] = [];
  const unpinned: string[] = [];
  for (const k of ["base_model", "trained_model", "dataset", "code"]) {
    const v = revisions[k];
    if (v === undefined || v === null) {
      if (params["require_all_revisions"] !== false && (k === "base_model" || k === "code")) unpinned.push(`${k} missing`);
      continue;
    }
    if (isPinnedRevision(v)) pinned.push(k);
    else unpinned.push(`${k}=${JSON.stringify(v)}`);
  }
  evidence.pinned_revisions = pinned;
  if (unpinned.length) {
    failures.push(`revisions not immutable pins: ${unpinned.join("; ")} — tags and branches drift, digests do not`);
  }

  if (evidence["metrics_recomputed"] !== true) {
    failures.push("metrics_recomputed must be true — re-derivation from artifacts, not copying of reported numbers");
  }
  if (!Array.isArray(evidence["deviations"])) {
    failures.push("deviations must be an array — empty means 'none', absence means unexamined");
  }
  const outcome = String(evidence["confirmatory_result"] ?? "");
  if (!OUTCOMES.has(outcome)) {
    failures.push(`confirmatory_result must be one of ${[...OUTCOMES].join("|")} — and note: all four pass, omission does not`);
  } else {
    evidence.confirmatory_result = outcome;
  }

  if (params["paper"] && String(evidence["paper"] ?? "") !== params["paper"]) {
    failures.push(`paper mismatch: market specifies ${String(params["paper"])}, evidence names ${String(evidence["paper"] ?? "none")}`);
  }
  if (!evidence["paper"]) failures.push("evidence.paper required — the replication must name what it replicates");
  evidence.evidence_sha256 = `sha256:${await sha256Hex(JSON.stringify(evidence))}`;
  return { failures, evidence };
}

export const atprotoPacks: DomainPack[] = [
  { name: "atproto-record", evidence_class: "platform-url", display: "AT Protocol record (DID→PDS walk, DSSE-verified)", validate: validateAtprotoRecord },
  { name: "ml-replication", evidence_class: "oracle-metric", display: "ML replication (process-validated, outcome-blind)", validate: validateMlReplication },
];
