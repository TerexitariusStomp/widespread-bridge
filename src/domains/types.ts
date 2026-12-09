// Domain-pack contract (vendored from widespread-protocol spec/domain-pack-v1).
// The protocol is domain-blind; a pack answers 4 checks: resolve →
// bind-identity → prove-work → bind-spec. Returns failures + evidence.
export interface MarketRef {
  id: string;
  spec?: string;
  specHash?: string;
  domain?: string;
  verification?: { class: string; params?: Record<string, unknown> };
  amount?: string;
  currency?: string;
  created_at?: number;
  /** MORE capacity objective — declared, optional (Stage A). */
  capacity?: import("../types").CapacityTag;
}

export interface ClaimRef {
  ref: string;                          // canonical artifact locator
  actor?: string;                       // claimed platform identity (handle)
  evidence?: Record<string, unknown>;
  commits?: string[];
  [k: string]: unknown;
}

export interface ValidateResult {
  failures: string[];
  evidence: Record<string, unknown>;
}

export type ValidateFn = (
  input: { market: MarketRef; claim: ClaimRef },
  ctx: { env: Record<string, string | undefined>; fetch: typeof fetch },
) => Promise<ValidateResult>;

export interface DomainPack {
  name: string;
  evidence_class: string;
  display: string;
  validate: ValidateFn;
}

/** Network-class resolve failure — the artifact couldn't be FETCHED due to
 *  infrastructure (network error, timeout, upstream 5xx), not because of
 *  anything the evidence shows. Distinct from affirmative content failures
 *  (404, malformed ref, missing DOI): infra failures are retryable and must
 *  never read as a verdict on the work — review.ts records all-net failure
 *  sets as "unverifiable", not "rejected". */
export const netFail = (msg: string) => `resolve-net: ${msg}`;
export const isNetFailure = (f: string) => f.startsWith("resolve-net:");

/** Classify a fetch outcome: null (threw) or 5xx → net-class; other non-ok
 *  (404/403/...) → affirmative content failure. Returns the failure string
 *  or null when the response is usable. */
export function fetchFailure(res: Response | null, what: string): string | null {
  if (!res) return netFail(`${what} unreachable — fetch failed (network/timeout)`);
  if (res.status >= 500) return netFail(`${what} unreachable — upstream ${res.status}`);
  if (!res.ok) return `resolve: ${what} — HTTP ${res.status}`;
  return null;
}
