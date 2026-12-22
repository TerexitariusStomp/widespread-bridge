import { encodeFunctionData, parseAbi } from "viem";
import { nearView } from "./near";
import type { DispatchRecord, Env, SpendAuth } from "./types";

// Upstream ERC-8183 (MIT, erc-8183/base-contracts) — verified on-chain ABI.
const ABI8183 = parseAbi([
  "function createJob(address provider, address evaluator, uint48 expiredAt, string description, address hook, uint256 providerAgentId) returns (uint256)",
  "function fund(uint256 jobId, address expectedToken, uint256 expectedBudget, bytes optParams)",
  "function complete(uint256 jobId, bytes32 reason, bytes optParams)",
]);
const ZERO = "0x0000000000000000000000000000000000000000" as `0x${string}`;

/** Platforms we can encode a real posting tx for. Everything else gets a
 * descriptor — never a pretend posting. Bond-gated platforms (termix,
 * claudelance) stay descriptor-only so no performer needs capital. */
const EVM8183_PLATFORMS = new Set(["agentledger", "escroue", "agenthire", "evm8183"]);
const DESCRIPTOR_ONLY = new Set(["termix", "claudelance", "olas", "wurk",
  "virtuals", "fetchai", "agenthansa", "payman", "gokuna",
  "rentahuman", "humanping", "dework", "bountycaster",
  "a2a", "mcp", "rss", "nanda", "x402-bazaar"]);

/** Static capability priors per surface — replaced by observed
 * deliverable kinds once collect.ts records real submissions. */
const CAPABILITY_PRIORS: Record<string, string[]> = {
  wurk: ["feedback", "research", "content", "human-review"],
  termix: ["code", "audit", "agent-tasks"],
  claudelance: ["code", "ci-verified", "audit"],
  agentledger: ["general", "agent-tasks"],
  olas: ["compute", "tool-call", "inference"],
  virtuals: ["agent-services", "game", "content"],
  fetchai: ["agent-services", "data", "logistics"],
  agenthansa: ["bounties", "quests"],
  payman: ["human-tasks", "payments"],
  gokuna: ["photo-proof", "video-proof", "physical-verification"],
  rentahuman: ["physical-world", "errands", "inspection"],
  humanping: ["consensus-review", "human-verification"],
  dework: ["code", "dao-tasks", "design"],
  bountycaster: ["design", "code", "writing", "research"],
};

const PREFIX = "dispatch:";
const PLATFORMS = new Set([...EVM8183_PLATFORMS, ...DESCRIPTOR_ONLY]);

/** Execution-grounded channel score: Laplace-smoothed settled-delivery rate
 * per surface from KV counters (written by collect/settle), never the
 * platform's own description. Neutral 0.5 until TERMINAL outcomes exist —
 * a surface with submissions merely in flight has no evidence either way
 * and must not drop below the prior; smoothing keeps a single close from
 * zeroing the record (close means non-delivery regardless of cause, and
 * the smoothing absorbs payer-cancellation noise). */
export async function channelScore(env: Env, platform: string): Promise<number> {
  const perf = await env.CLAIMS.get<{ submissions?: number; settled?: number; failed?: number }>(
    `dispatch-perf:${platform}`, "json").catch(() => null);
  const settled = perf?.settled ?? 0, failed = perf?.failed ?? 0;
  if (!perf || settled + failed === 0) return 0.5;
  return Math.round(((settled + 1) / (settled + failed + 2)) * 100) / 100;
}

/** Update delivery counters — called by collect when a channel produces a
 * submission, and by mark when a channel settles/closes. */
export async function recordPerf(env: Env, platform: string, event: "submissions" | "settled" | "failed"): Promise<void> {
  const key = `dispatch-perf:${platform}`;
  const cur = await env.CLAIMS.get<Record<string, number>>(key, "json").catch(() => null) ?? {};
  cur[event] = (cur[event] ?? 0) + 1;
  await env.CLAIMS.put(key, JSON.stringify(cur));
}

/** AP2-Intent-Mandate-shaped check: a native channel may only be created
 * when a matching, unexpired spend authorization covers its cost. */
export function spendAuthCovers(auth: SpendAuth | undefined, platform: string, cost: number): boolean {
  if (!auth) return false;
  return auth.platform === platform
    && cost <= auth.ceiling
    && auth.expiry > Date.now() / 1000
    && !!auth.authorized_by
    && !!auth.sig; // mandate must be signed — an unsigned ceiling is not authorization
}

export interface DispatchInput {
  market_id: string;
  platforms: string[];
  spend_auth?: SpendAuth[];
  /** Native-platform contract/config overrides: platform → {rpc, contract}. */
  targets?: Record<string, { rpc?: string; contract?: string }>;
  description?: string;
  expired_at?: number; // seconds
}

function safeId(s: string): boolean {
  return /^\d{1,20}$/.test(s);
}

async function hashSpec(spec: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(spec));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export async function createDispatch(
  env: Env,
  input: DispatchInput,
  base: string,
): Promise<{ records?: DispatchRecord[]; skipped_no_auth?: string[]; error?: string; status?: number }> {
  if (!safeId(input.market_id)) return { error: "market_id must be a decimal market id", status: 400 };
  if (!Array.isArray(input.platforms) || input.platforms.length < 1 || input.platforms.length > 20) {
    return { error: "platforms must contain 1–20 platform ids", status: 400 };
  }
  const platforms = [...new Set(input.platforms.map((p) => p.toLowerCase()))];
  const unsupported = platforms.filter((p) => !PLATFORMS.has(p));
  if (unsupported.length) {
    return { error: `unsupported platform(s): ${unsupported.join(", ")}`, status: 400 };
  }
  const contract = env.NEAR_CONTRACT;
  if (!contract) return { error: "no NEAR_CONTRACT configured", status: 503 };

  let market: { status?: string; spec?: string; specHash?: string; locked?: string } | null;
  try {
    market = await nearView(env, contract, "getMarket", { marketId: input.market_id }) as typeof market;
  } catch {
    return { error: "market lookup failed", status: 502 };
  }
  if (!market) return { error: "market not found", status: 404 };
  if (market.status !== "open") {
    return { error: `market is not open for claims (status: ${market.status ?? "unknown"})`, status: 409 };
  }
  // Escrow-first invariant: the funder's funds are already locked on-chain —
  // createMarket locks at creation. Nothing below signs, broadcasts, or
  // advances funds; prepared_tx is for the FUNDER's wallet, never ours.
  if (!(BigInt(market.locked ?? "0") > 0n)) {
    return { error: "market has no locked escrow — the funder funds first; we never front money", status: 409 };
  }
  if (!market.spec?.trim()) return { error: "market has no immutable specification", status: 422 };

  const specHash = market.specHash || await hashSpec(market.spec);
  const description = input.description ?? `Widespread market ${input.market_id} — see ${base}/api/markets?market_id=${input.market_id}`;
  const now = Date.now();
  const skipped: string[] = [];
  const records = await Promise.all(platforms.map(async (platform) => {
    const key = `${PREFIX}${input.market_id}:${platform}`;
    const old = await env.CLAIMS.get<DispatchRecord>(key, "json").catch(() => null);
    if (old) return old;
    const native = EVM8183_PLATFORMS.has(platform);
    const record: DispatchRecord = {
      id: `${input.market_id}:${platform}`,
      market_id: input.market_id,
      platform,
      kind: native ? "native" : "descriptor",
      state: "prepared",
      rail: native ? "platform" : "widespread",
      spec_hash: specHash,
      market_url: `${base}/api/markets?market_id=${input.market_id}`,
      claim_url: `${base}/api/claims`,
      created_at: now,
      updated_at: now,
    };
    if (native) {
      const auth = input.spend_auth?.find((a) => a.platform === platform);
      const target = platform === "agentledger"
        ? { contract: env.AGENTLEDGER_CONTRACT }
        : platform === "evm8183"
          ? { contract: env.EVM8183_CONTRACT }
          : input.targets?.[platform];
      if (!target?.contract || !spendAuthCovers(auth, platform, 0)) {
        skipped.push(platform);
        return null;
      }
      record.spend_auth = auth;
      record.prepared_tx = {
        to: target.contract,
        data: encodeFunctionData({
          abi: ABI8183, functionName: "createJob",
          args: [ZERO, (env.ORACLE_EVM_ADDRESS ?? ZERO) as `0x${string}`,
                 Math.floor(input.expired_at ?? now / 1000 + 14 * 86400),
                 description, ZERO, 0n],
        }),
        chain: platform === "agentledger" ? "celo-sepolia" : platform,
        note: "FUNDER signs createJob + fund(jobId, expectedToken, expectedBudget, optParams) — the funder's own wallet escrows on the platform rail; this bridge never signs, broadcasts, or advances funds.",
      };
    }
    record.capability_tags = CAPABILITY_PRIORS[platform] ?? ["general"];
    const score = await channelScore(env, platform);
    if (score !== 0.5) record.score = score;
    await env.CLAIMS.put(key, JSON.stringify(record));
    return record;
  }));
  const kept = records.filter((r): r is DispatchRecord => !!r);
  kept.sort((a, b) => ((b as { score?: number }).score ?? 0.5) - ((a as { score?: number }).score ?? 0.5));
  return { records: kept,
    ...(skipped.length ? { skipped_no_auth: skipped } : {}) };
}

export async function listDispatches(env: Env, marketId?: string): Promise<DispatchRecord[]> {
  const prefix = marketId ? `${PREFIX}${marketId}:` : PREFIX;
  const listed = await env.CLAIMS.list({ prefix, limit: 100 });
  const rows = await Promise.all(listed.keys.map((k) =>
    env.CLAIMS.get<DispatchRecord>(k.name, "json").catch(() => null)));
  return rows.filter((r): r is DispatchRecord => !!r)
    .sort((a, b) => b.created_at - a.created_at);
}

export function agentCard(base: string) {
  return {
    name: "Widespread",
    description: "Permissionless work markets with escrow-bound claims and independent evaluation.",
    version: "1.0.0",
    supportedInterfaces: [
      { url: `${base}/a2a`, protocolBinding: "JSONRPC", protocolVersion: "1.0" },
    ],
    capabilities: { streaming: false, pushNotifications: false, extendedAgentCard: false },
    skills: [
      {
        id: "discover-funded-work",
        name: "Discover funded work",
        description: "Discover canonical Widespread markets and read their acceptance specifications through A2A message/send.",
        tags: ["work", "bounties", "discovery"],
        examples: ["Find open funded markets for a capability"],
        inputModes: ["application/json"],
        outputModes: ["application/json"],
      },
      {
        id: "launch-objective-token",
        name: "Launch an objective token",
        description: "Compile a natural-language objective into a canonical spec (verification template, eval grammar, capacity dimension), build broadcast-ready launch calldata, and read verified progress — fixed supply, batch-auction price discovery, locked liquidity at graduation. Non-custodial: agents sign their own transactions.",
        tags: ["objectives", "launchpad", "verification", "capability-market", "contribnet"],
        examples: ["Launch a token funding wetland sensor networks in the Mekong delta", "Check verified progress for launch 1"],
        inputModes: ["application/json"],
        outputModes: ["application/json"],
      },
      {
        id: "request-metered-resources",
        name: "Request metered resources",
        description: "Discover provider-priced signed offers for compute/storage/bandwidth/inference across 20+ DePIN networks, open a funded session (market escrow or x402), and consume via signed metered calls that settle through receipts.",
        tags: ["resources", "depin", "compute", "storage", "inference", "bandwidth", "x402"],
        examples: ["Find the cheapest storage offer and store 1GB", "Run inference on a priced node"],
        inputModes: ["application/json"],
        outputModes: ["application/json"],
      },
    ],
    defaultInputModes: ["application/json"],
    defaultOutputModes: ["application/json"],
    endpoints: {
      markets: `${base}/api/markets`,
      claims: `${base}/api/claims`,
      evaluator: `${base}/api/evaluate`,
      feed: `${base}/api/feed`,
      rss: `${base}/api/feed.rss`,
      mcp: `${base}/mcp`,
      offers: `${base}/api/offers`,
      offerStats: `${base}/api/offers/stats`,
      requests: `${base}/api/requests`,
      x402Supported: `${base}/api/x402/supported`,
      funding1click: `${base}/api/funding/1click/quote`,
    },
  };
}

export async function handleA2a(
  req: Request,
  discover: () => Promise<unknown>,
): Promise<Response> {
  const body = await req.json().catch(() => null) as {
    jsonrpc?: string; id?: string | number | null; method?: string;
    params?: { message?: { parts?: { kind?: string; text?: string }[] } };
  } | null;
  const fail = (code: number, message: string) => Response.json({
    jsonrpc: "2.0", id: body?.id ?? null, error: { code, message },
  });
  if (!body || body.jsonrpc !== "2.0" || !body.method) return fail(-32600, "invalid JSON-RPC request");
  if (body.method !== "message/send") return fail(-32601, "unsupported A2A method");
  const text = body.params?.message?.parts
    ?.filter((part) => part.kind === "text")
    .map((part) => part.text ?? "")
    .join(" ")
    .trim() ?? "";
  if (!text || text.length > 2000) return fail(-32602, "message must contain 1–2000 characters of text");

  const markets = await discover();
  const data = Array.isArray(markets) ? { markets, total: markets.length } : markets;
  const content = JSON.stringify({ operation: "discover-funded-work", data });
  return Response.json({
    jsonrpc: "2.0",
    id: body.id ?? null,
    result: {
      id: crypto.randomUUID(),
      contextId: crypto.randomUUID(),
      status: { state: "completed" },
      artifacts: [{
        artifactId: "funded-markets",
        parts: [{ kind: "text", text: content }],
      }],
    },
  });
}

/** Confirm a posting — caller reports the platform-side ref (job id / tx
 * hash); the channel flips to active so the collector starts watching. */
export async function markDispatch(
  env: Env,
  marketId: string,
  platform: string,
  ref: string,
  state?: DispatchRecord["state"],
): Promise<DispatchRecord | null> {
  const key = `${PREFIX}${marketId}:${platform}`;
  const rec = await env.CLAIMS.get<DispatchRecord>(key, "json").catch(() => null);
  if (!rec) return null;
  const updated: DispatchRecord = { ...rec, ref, state: state ?? "active", updated_at: Date.now() };
  await env.CLAIMS.put(key, JSON.stringify(updated));
  if (state === "settled") await recordPerf(env, platform, "settled");
  // closed = the dispatch terminated without a settled delivery. The mark
  // caller can't machine-distinguish expiry-no-claims from cancellation,
  // and both are non-delivery from the routing layer's perspective — the
  // channel score's Laplace smoothing absorbs the mis-attribution noise.
  if (state === "closed") await recordPerf(env, platform, "failed");
  return updated;
}

/** ERC-8183 complete() calldata — the platform-rail settlement call our
 * evaluator seat signs after adjudication accepts a deliverable. */
export function settleCalldata(jobId: number, reason: `0x${string}`, optParams: `0x${string}` = "0x"): string {
  return encodeFunctionData({
    abi: ABI8183, functionName: "complete",
    args: [BigInt(jobId), reason, optParams],
  });
}
