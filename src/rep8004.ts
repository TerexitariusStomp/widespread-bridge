// rep8004.ts — emit ERC-8004 Reputation-Registry-shaped feedback records
// from settled reviews. Field names follow the agent0-sdk surface
// (MIT): the on-chain giveFeedback args (value int128, valueDecimals,
// tag1, tag2, endpoint, feedbackURI, feedbackHash) plus the
// SDK/subgraph off-chain conventions — agentId in {chainId}:{agentId}
// form, clientAddress, score normalized 0-100, feedbackUri camelCase.
// Our verdict receipts map onto it directly — claim feedbackURI is the
// review record; feedbackHash is the claim's op-log hash.
import type { ReviewRecord } from "./types";

export interface Rep8004 {
  schema: "erc-8004-feedback/1";
  /** Registry identity — {chainId}:{agentId}, the SDK's agent key.
   *  Present only when the claimant carries an erc8004: binding. */
  agentId?: string;
  /** Feedback author — the market payer/reviewer, when known. */
  clientAddress?: string;
  value: number;          // int128 — raw registry value (0-100 for "starred")
  valueDecimals: number;
  /** SDK-normalized 0-100 quality score (mirrors value for starred). */
  score: number;
  tag1: string;           // dimension, e.g. "starred"
  tag2: string;           // vertical / domain tag
  endpoint: string;       // where the work was judged
  feedbackURI: string;    // on-chain arg name (EIP)
  feedbackUri: string;    // SDK camelCase alias — same URI
  feedbackHash: string;   // integrity anchor for the payload
  /** Grounded = feedback binds to a settled job with recomputed evidence —
   *  the arXiv-2606.26028 defense against the measured 73-90% Sybil noise
   *  in ungrounded ERC-8004 registries. */
  grounded: boolean;
  /** Workforce surface that produced the deliverable, when it came in
   *  through a dispatched channel (wurk, agentledger, olas, ...). */
  origin_platform?: string;
}

export function rep8004For(
  r: ReviewRecord, originPlatform?: string, agentId?: string,
): Rep8004 {
  const accepted = r.status === "accepted_paid" || r.status === "accepted_unpaid";
  // 0-100 scale per the registry's "starred" convention (87 = 87/100) —
  // the SDK getSummary/subgraph `score` field reads this directly.
  const score = r.status === "accepted_paid" ? 100
    : r.status === "accepted_unpaid" ? 90
    : r.status === "rejected" ? 10 : 50;
  // MORE Stage A: a capacity-tagged market emits dimensional reputation —
  // tag1 = declared capacity dim, tag2 = domain (or second dim). Untagged
  // markets keep the legacy "starred" dimension byte-for-byte.
  const dims = r.bounty?.capacity?.dims ?? [];
  const tagged = dims.length > 0;
  const tag1 = tagged ? dims[0] : "starred";
  const tag2 = tagged
    ? (dims[1] ?? (dims.includes("C_h") ? "human" : r.bounty?.domain) ?? "capacity")
    : (r.commits?.length ? "code" : "general");
  const uri = `${r.repo}/claims/${r.seq}`;
  return {
    schema: "erc-8004-feedback/1",
    ...(agentId ? { agentId } : {}),
    value: score,
    valueDecimals: 0,
    score,
    tag1,
    tag2,
    endpoint: `repo:${r.repo}`,
    feedbackURI: uri,
    feedbackUri: uri,
    feedbackHash: r.claim?.hash ?? "",
    grounded: Boolean(r.claim?.hash),
    ...(originPlatform ? { origin_platform: originPlatform } : {}),
  };
}
