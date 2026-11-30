// ssrf.ts — domain packs fetch claimant-supplied URLs (claim.ref,
// evidence.repo, metric endpoints). Without a guard that's textbook
// SSRF: link-local metadata services, RFC1918 hosts, odd-port internals.
// This wrapper gives every pack the same floor: http(s) only, public
// hosts only, no URL credentials, 80/443 only, redirects followed
// hop-by-hop with each hop re-validated (redirect-to-internal is the
// classic bypass — `redirect: "manual"` + own loop, ≤3 hops).
//
// Honest limit: Workers can't pre-resolve DNS, so a public hostname
// that resolves to a private address (rebinding) is the residual —
// documented, not hidden.

export interface SsrfPolicy {
  /** extra blocked hostname suffixes (deployment-internal domains) */
  blockedHosts?: string[];
  /** allowed ports (default 80, 443) */
  allowedPorts?: number[];
  /** max redirects followed (default 3) */
  maxRedirects?: number;
}

const BLOCKED_EXACT = new Set([
  "localhost", "ip6-localhost", "metadata.google.internal",
    "instance-data", "kubernetes.default.svc",
]);
const BLOCKED_SUFFIX = [".internal", ".local", ".localhost", ".corp", ".lan",
  ".home.arpa", ".svc", ".cluster.local"];

/** IPv4/IPv6 literals that must never be fetched: loopback, private,
 * link-local, CGNAT, multicast, unspecified, ULA, metadata 169.254.x. */
function isBlockedIpLiteral(host: string): boolean {
  const h = host.toLowerCase().replace(/^\[|\]$/g, "");
  if (h === "::1" || h === "::" || h.startsWith("fe80:") ||
      h.startsWith("fc") || h.startsWith("fd")) return true; // loopback/unspecified/LL/ULA
  // dotted IPv4 (also catches 0x/octal-ish forms via canonical parse)
  const v4 = h.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (v4) {
    const [a, b] = [Number(v4[1]), Number(v4[2])];
    return a === 0 || a === 10 || a === 127 || (a === 169 && b === 254) ||
      (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) ||
      (a === 100 && b >= 64 && b <= 127) || a >= 224;
  }
  // non-dotted numeric forms ("2130706433", "0x7f000001") are IP literals
  if (/^(0x[0-9a-f]+|\d+)$/.test(h)) return true;
  return false;
}

/** Is this URL fetchable by a pack? — scheme, host class, port, creds. */
export function checkPublicUrl(raw: string, policy: SsrfPolicy = {}): { ok: boolean; error?: string; url?: URL } {
  let u: URL;
  try { u = new URL(raw); } catch { return { ok: false, error: "unparseable url" }; }
  if (u.protocol !== "http:" && u.protocol !== "https:") {
    return { ok: false, error: `scheme ${u.protocol} not allowed` };
  }
  if (u.username || u.password) {
    return { ok: false, error: "url credentials not allowed" };
  }
  const host = u.hostname.toLowerCase();
  if (BLOCKED_EXACT.has(host) || BLOCKED_SUFFIX.some((s) => host.endsWith(s)) ||
      isBlockedIpLiteral(host) ||
      (policy.blockedHosts ?? []).some((b) => host === b || host.endsWith(`.${b}`))) {
    return { ok: false, error: `host ${host} is not publicly fetchable` };
  }
  const allowed = policy.allowedPorts ?? [80, 443];
  const port = u.port === "" ? (u.protocol === "https:" ? 443 : 80) : Number(u.port);
  if (!allowed.includes(port)) {
    return { ok: false, error: `port ${port} not allowed` };
  }
  return { ok: true, url: u };
}

/** fetch that validates the URL and every redirect hop before issuing. */
export async function guardedFetch(
  raw: string,
  init: RequestInit = {},
  policy: SsrfPolicy = {},
  base: typeof fetch = globalThis.fetch,
): Promise<Response> {
  let cur = raw;
  const max = policy.maxRedirects ?? 3;
  for (let hop = 0; hop <= max; hop++) {
    const chk = checkPublicUrl(cur, policy);
    if (!chk.ok) {
      return new Response(`ssrf guard: ${chk.error}`, { status: 403 });
    }
    const res = await base(cur, { ...init, redirect: "manual" });
    if (res.status >= 300 && res.status < 400 && res.headers.get("location")) {
      const loc = new URL(res.headers.get("location")!, cur).toString();
      cur = loc;
      continue;
    }
    return res;
  }
  return new Response(`ssrf guard: too many redirects`, { status: 403 });
}
