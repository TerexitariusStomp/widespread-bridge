// Auth helpers — the money-minting surfaces must fail CLOSED.
// isAuthorized covers ops/admin routes: open only when ADMIN_TOKEN is
// set and the bearer matches, or when DEV_OPEN=1 is explicitly set for
// local/testnet runs (never implicit — an unset token no longer opens
// every admin endpoint by default).
import type { Env } from "./types";

export function isAuthorized(req: Request, env: Env): boolean {
  if (!env.ADMIN_TOKEN) return env.DEV_OPEN === "1" || env.DEV_OPEN === "true";
  return req.headers.get("authorization") === `Bearer ${env.ADMIN_TOKEN}`;
}

/** Bot-verdict credential: the review bot's own token, falling back to
 * the shared secrets, or DEV_OPEN for local runs. The bearer is the
 * bot's credential — body.bot remains a record field, not the auth. */
export function botVerdictAuthorized(req: Request, env: Env): boolean {
  const token = env.BOT_VERDICT_TOKEN ?? env.ATTEST_SECRET ?? env.ADMIN_TOKEN;
  if (!token) return env.DEV_OPEN === "1" || env.DEV_OPEN === "true";
  return req.headers.get("authorization") === `Bearer ${token}`;
}
