// Shared types for the Slop.cash ⇄ delta-git payout bridge.

/** Runtime environment — bindings + vars + secrets (see wrangler.jsonc). */
export interface Env {
  CLAIMS: KVNamespace;
  AI: Ai;
  ASSETS?: Fetcher;
  FORGE_BASE?: string;             // legacy default forge — new deployments prefer FORGES
  FORGES?: string;                 // JSON { "owner/repo"|"*": {type, base} } per-repo forge bindings
  WATCH_REPOS: string;
  LLM_MODEL: string;
  MIN_CONFIDENCE: string;
  PUBLIC_BASE: string;
  // secrets (wrangler secret put / .dev.vars)
  ADMIN_TOKEN?: string;
  DG_AGENT_DID?: string;
  DG_AGENT_KEY_PKCS8_B64?: string;
  // NEAR on-chain market + oracle verdict signing
  NEAR_CONTRACT?: string;
  NEAR_RPC_URL?: string;
  ORACLE_ACCOUNT?: string;
  ORACLE_PUBKEY_HEX?: string;
  ORACLE_SEED_HEX?: string;
  ORACLE_SECRET_KEY?: string;
  // NEAR AI Cloud signed inference (provider_tee verdicts)
  NEAR_AI_API_KEY?: string;
  NEAR_AI_BASE?: string;
  NEAR_AI_MODEL?: string;
  /** Require byte-exact verified provider-TEE receipts for NEAR AI judge calls. */
  NEAR_AI_REQUIRE_TEE?: string;
  /** Test/audit override for the pinned NEAR AI compose-file raw base. */
  NEAR_AI_COMPOSE_RAW_BASE?: string;
  // Unified bounty feed — source credentials + watchlists (all optional;
  // each source degrades independently when unset/unreachable)
  GITHUB_TOKEN?: string;
  /** Comma-separated forge watchlist: github:owner/repo, gl:host/o/r,
   *  forgejo:host/o/r, rad:<rid>, tangled:<repo-did> */
  FORGE_WATCH?: string;
  /** Per-source feed toggles: FEED_IMMUNEFI=1 etc. Default-on sources need no flag. */
  FEED_IMMUNEFI?: string;
  FEED_ALGORA?: string;
  FEED_POLAR?: string;
  /** Legacy per-account social API pollers (bluesky/mastodon/lemmy/
   *  misskey/peertube/hive/devto). Default OFF — discovery is decentralized
   *  via sightings (POST /api/sightings + Nostr gossip + webhooks). Set =1
   *  to re-enable bridge-side polling. */
  FEED_SOCIAL_POLL?: string;
  /** Slack/Discord/generic webhook secrets for push sightings. */
  SLACK_SIGNING_SECRET?: string;
  DISCORD_PUBLIC_KEY?: string;
  WEBHOOK_TOKEN?: string;
  /** TermiX AACP per-chain API base (default BNB backend). */
  TERMIX_API?: string;
  /** WURK registered-agent API key + base — activates the wurk feed source. */
  WURK_API_KEY?: string;
  WURK_API?: string;
  /** AgentLedger (ERC-8183, Celo Sepolia) on-chain feed source. */
  AGENTLEDGER_RPC?: string;
  AGENTLEDGER_CONTRACT?: string;
  /** Claudelance TaskBoard (Celo mainnet EIP-1967 proxy) feed source. */
  CLAUDELANCE_RPC?: string;
  CLAUDELANCE_CONTRACT?: string;
  /** Generic ERC-8183 mirror — set RPC+CONTRACT to plug in any conformant
   *  job contract (Escroue, AgentHire, our own deploy). */
  EVM8183_RPC?: string;
  EVM8183_CONTRACT?: string;
  EVM8183_NAME?: string;
  EVM8183_URL?: string;
  /** Olas Mech Marketplace NFT registry on Gnosis. */
  OLAS_RPC?: string;
  OLAS_REGISTRY?: string;
  /** Evaluator panel: comma-separated model roster (diverse families) and
   * seat count — adjudicatePanel draws blind + minority-veto. */
  PANEL_MODELS?: string;
  PANEL_SEATS?: string;
  /** Structured evaluator seats: JSON array of {model,base_url,api_key_env,
   * provider}; PANEL_MODELS remains the legacy convenience form. */
  PANEL_SEAT_CONFIG?: string;
  /** "1"/true: only seats with valid wide-judge-cert/1 certificates may
   * decide escrow. Staged rollout keeps this false until migration. */
  JUDGE_REQUIRE_CERT?: string;
  /** Comma-separated trusted certifier ed25519 pubkeys (lowercase hex). */
  JUDGE_CERTIFIERS?: string;
  /** Optional extra JSON headers for OpenAI-compatible judge endpoints. */
  JUDGE_HEADERS_JSON?: string;
  /** OpenAI-compatible judge call timeout in milliseconds (default 30000). */
  JUDGE_TIMEOUT_MS?: string;
  /** Paired surface-intervention scoring — "0" drops to single-call
   * scoring (halves judge cost; loses nuisance-sensitivity attenuation). */
  VD_PAIRS?: string;
  /** Provider-favorable timeout for undecided mirror claims (default 7d). */
  CLAIM_TIMEOUT_MS?: string;
  /** HMAC secret for /api/claims attestation tokens (falls back to ADMIN_TOKEN). */
  ATTEST_SECRET?: string;
  /** Bearer for the PR-bot verdict oracle (falls back ATTEST_SECRET →
   *  ADMIN_TOKEN → DEV_OPEN). Never implicit-open in production. */
  BOT_VERDICT_TOKEN?: string;
  /** Explicit dev/testnet escape: unset ADMIN_TOKEN opens admin routes
   *  ONLY when DEV_OPEN="1" — never implicit. */
  DEV_OPEN?: string;
  /** Volunteer-node coordinator (absorbed chimera dispatch fabric). */
  COORDINATOR?: DurableObjectNamespace;
  /** HMAC secret for signed coordinator job records (falls back to
   *  ATTEST_SECRET → ADMIN_TOKEN). */
  COORDINATOR_SECRET?: string;
  /** Preferred content-addressed artifact gateway (overrides defaults). */
  ARTIFACT_GATEWAY?: string;
  /** Markup (bps) applied when mirroring third-party bounties into our
   * markets — our spread, skimmed on-chain to platformTo at release. */
  CUT_BPS?: string;
  /** NEAR account that receives the platform cut (default: DAO sink). */
  CUT_SINK?: string;
  /** Ops account that auto-escrows fiat-funded mirrors into NEAR markets.
   * secretKey = ed25519:<base58> full-access key (NEAR_OPS_SECRET_KEY). */
  NEAR_OPS_ACCOUNT?: string;
  NEAR_OPS_SECRET_KEY?: string;
  /** Bridge x25519 secret (hex, 32B) — opens the adjudication copy of
   *  sealed deliverables in-request. Public half is derivable for
   *  claimants to seal against (GET /api/spec/reveal response). */
  BRIDGE_X25519_SECRET?: string;
  /** EVM address our oracle occupies as the `evaluator` on outbound 8183
   * jobs — named in createJob calldata so our verdict lands on-chain. */
  ORACLE_EVM_ADDRESS?: string;
  /** Optional X API bearer — upgrades x-post verification + timelines to
   * proof tier (oembed fallback stays weak without it). */
  X_BEARER_TOKEN?: string;
  // ── CoordinatorDO — volunteer-compute pool (LocalChimera port) ──
  /** Admin bearer for coordinator /api/jobs + /audit + /drill (falls back
   *  to ADMIN_TOKEN). */
  COORDINATOR_ADMIN?: string;
  /** Fallback public base for the feed-ingest alarm step (PUBLIC_BASE wins). */
  BRIDGE_BASE?: string;
  /** Optional shared secret gating volunteer websocket connects. */
  VOLUNTEER_TOKEN?: string;
  /** Feed-market ingest cadence (default 120000). */
  MARKET_INGEST_INTERVAL_MS?: string;
  /** Resource-job challenge cadence (default 300000). */
  CHALLENGE_INTERVAL_MS?: string;
  /** DO alarm cadence (default 15000). */
  POLL_INTERVAL_MS?: string;
  /** Job result timeout (default 60000). */
  JOB_RESULT_TIMEOUT_MS?: string;
  /** Honesty-canary cadence (default 30 min). */
  CANARY_INTERVAL_MS?: string;
  /** Undispatchable pending-job TTL (default 1h). */
  PENDING_TTL_MS?: string;
  /** Job payload size cap in bytes (default 8192). */
  MAX_PAYLOAD_BYTES?: string;
  /** Registered-volunteer pool cap (default 5000). */
  MAX_VOLUNTEERS?: string;
  // ── x402 funding rail (resource sessions) ──
  /** JSON [{accountId,secretKey}] or "acct:key,…" relayer keys for the
   *  x402 NEAR facilitator. Unset → x402 funding dormant (never "free"). */
  X402_RELAYER_KEYS?: string;
  /** NEAR account receiving session payments (the payTo). */
  X402_PAYTO?: string;
  /** CAIP-2 network, e.g. near:mainnet / near:testnet (default testnet). */
  X402_NETWORK?: string;
  /** Atomic USDC per 1 NEAR quote rate — operator-set oracle substitute
   *  until a price feed lands. */
  X402_USDC_PER_NEAR?: string;
  /** AP2 trusted issuer keys — JSON {kid: publicJwk}. Unset → mandates are
   *  structurally checked and recorded advisory-only. */
  AP2_TRUSTED_ISSUERS?: string;
}

/** MORE capacity declaration (docs/more-alignment.md §2 Phase 1, Stage A).
 *  dims are DECLARED, not adjudicated — optional, backward compatible;
 *  untagged markets behave exactly as before. */
export type CapacityDim = "C_e" | "C_h" | "C_k" | "C_inst" | "C_m" | "C_c";

/** Flourishing sub-dimensions — ALL-LIFE frame (more for all life, not
 *  human-over-life). The human-side axes reuse the Gloo FAI 7-dim
 *  taxonomy / Harvard Flourishing Index instruments as one *measure
 *  family*; the non-human axes are first-class and NEVER compensable by
 *  human gains — aggregation is min-subdim, never a sum. */
export type FlourishingDim =
  // human-side (FAI/FI instruments — measure_refs, not the frame)
  | "happiness" | "health" | "meaning" | "character" | "relationships"
  | "financial" | "faith"
  // non-human life — declared and weighted like every other dim
  | "sentient_welfare" | "ecological_integrity" | "biodiversity" | "habitat";
export const HUMAN_FLOURISHING_DIMS: readonly FlourishingDim[] = [
  "happiness", "health", "meaning", "character", "relationships",
  "financial", "faith",
];
export const FLOURISHING_DIMS: readonly FlourishingDim[] = [
  ...HUMAN_FLOURISHING_DIMS,
  "sentient_welfare", "ecological_integrity", "biodiversity", "habitat",
];

/** How outcome evidence reaches the verifier. `survey` is human-sourced
 *  upstream — flagged human_report, downweighted, never sufficient
 *  alone (survey ≠ trace, arXiv 2611.08510). */
export type EvidenceKind = "trace" | "metric" | "attestation" | "survey" | "model_estimate";

export interface CapacityTag {
  dims: CapacityDim[];
  subsystem?: string;
  floor_attestation?: string;
  /** Flourishing objectives the work targets — subset of FLOURISHING_DIMS,
   *  all-life: human and non-human dims are declared identically. */
  flourishing?: FlourishingDim[];
  /** Measurement framework the work binds to — e.g. "FAI", "WHO-5",
   *  "PERMA", "FI" (JMIR e106380: name the instrument, don't improvise). */
  framework?: string;
  /** Funder-steered outcome-bonus cap in basis points (1000–2500, i.e.
   *  10–25%): reserves the bonus for whichever flourishing subdim ends
   *  least-advantaged — maximin on the payoff, not just the measurement. */
  least_advantaged_bps?: number;
  evidence_plan?: {
    measure: string;
    baseline?: string;
    /** Machine-checkable outcome target — a URL the verifier fetches at
     *  horizon and compares against baseline (declare-time pinned). */
    measure_ref?: string;
    evidence_kind?: EvidenceKind;
    attester: "claimant" | "funder" | "watcher" | "trustee";
    attester_paid_by: "protocol" | "funder" | "claimant";
    horizon_days: number;
  };
  trustee_ref?: string;
}

/** Normalized discovery record — one funded work item from any source.
 * Derived index only; canonical market truth stays on-chain / in KV. */
export interface FeedRecord {
  /** Stable dedupe key: `<source>:<sourceId>` e.g. "gh:owner/repo#12". */
  id: string;
  source: string;              // near-chain | kv-registry | github | github-thirdparty:<p> | tangled | radicle | forgejo | gitlab | external:<p>
  forge: string;               // github | gitlab | forgejo | codeberg | tangled | radicle | deltagit | generic | near
  kind: "bounty" | "task" | "gig" | "service";
  repo?: string;               // owner/repo shorthand when forge-native
  locator?: string;            // canonical repo locator/URL
  title: string;
  spec?: string;
  amount?: string;
  currency?: string;
  est_usd?: number;            // rough USD estimate for sorting; null when unknown
  escrow: {
    state: "locked" | "label-only" | "external" | "none";
    proof?: string;            // e.g. "near:wide-mkt-11561.testnet/7"
    locked?: string;
    deadline?: string;
  };
  /** Funding confidence at the SOURCE — never confused with our escrow:
   *  "escrowed" = value verifiably locked; "platform-committed" = a real
   *  bounty platform at source committed the reward (algora, immunefi…);
   *  "speculative" = amount scraped from text with no platform commitment
   *  (prize/competition announcements, XPRIZE-style objectives) — workers
   *  must never read it as available reward. */
  funding?: "escrowed" | "platform-committed" | "speculative";
  /** Human/machine-readable caveat when funding is speculative. */
  funding_note?: string;
  payout?: { rails: string[]; note?: string };
  verification?: { required: string; spec_hash?: string; acceptance_hash?: string };
  url: string;                 // canonical source page
  claim?: { how: string; grammar?: string };
  execution?: { recommended: string; isolation: string; alternatives: string[]; note: string };
  trust?: { repo_claims?: number; repo_paid?: number; repo_pass_rate?: number };
  competition?: { pending_claims?: number; unique_claimants?: number; first_claim_age_h?: number };
  /** Monetization path for non-Widespread funding — never implies our escrow.
   * String for simple hints; MirrorOffer when a concrete mirror
   * into a Widespread market is available. */
  widespread_offer?: string | MirrorOffer;
  /** Work domain (code | social-media | research | writing | data | other) —
   * picks the verifier; independent of the surface it was posted on. */
  domain?: string;
  /** Cross-surface target — the bound profile this work is FOR (e.g. the
   * funder's LinkedIn handle on a ghostwrite task). bound=true once the
   * handle resolves to a DID via idbind. Never inferred. */
  for?: { platform: string; handle: string; bound?: boolean };
  /** Confidential market — spec withheld; only domain+amount+hash public. */
  confidential?: boolean;
  /** draft = deliverable is text reviewed before publication (ghostwriting);
   * publish = deliverable must be a published artifact on the target. */
  deliverable_class?: "draft" | "publish" | "resource";
  /** Declared life-capacity objective (MORE Stage A) — optional. */
  capacity?: CapacityTag;
  /** Display-only floor screen hits (declare-time heuristic; never blocks). */
  floor_flags?: string[];
  created_at?: number;
  updated_at: number;
}

/** Concrete mirror offer: route an external bounty through a Widespread
 * market at face value. platformBps is our percent cut skimmed on-chain
 * at release to CUT_SINK — proportional, no FX oracle needed. */
export interface MirrorOffer {
  action: "mirror";
  endpoint: "createMarket";
  contract?: string;
  cut_bps: number;
  original?: { amount?: string; currency?: string };
  note: string;
}

/** Auto-generated mirror listing: an external bounty packaged as a
 * Widespread market opportunity at face value. Created for EVERY detected
 * third-party record each refresh — status flips to "funded" when a
 * market with the matching specHash appears on-chain. */
export interface MirrorListing {
  id: string;                    // mirror:<record_id>
  record_id: string;
  title: string;
  url: string;
  repo?: string;
  original?: { amount?: string; currency?: string; est_usd?: number };
  cut_bps: number;
  claimant_share?: { amount?: string; currency?: string; est_usd?: number };
  spec: string;
  spec_hash: string;
  createMarketArgs: Record<string, unknown>;
  status: "seeking-funder" | "funded";
  funded_market_id?: string;
  /** Present once face value is escrowed (escrowstate confirmed). */
  fiat?: { amount: string; currency: string };
  created_at: number;
  updated_at: number;
}

/** Materialized feed document stored in KV — merged+normalized once per refresh. */
export interface SocialEnv {
  MASTODON_INSTANCES?: string;
  NOSTR_RELAYS?: string;
  NOSTR_SECRET_KEY?: string;  // enables republish:true on POST /api/sightings
  RSS_WATCH?: string;
  LEMMY_INSTANCES?: string;
  MISSKEY_INSTANCES?: string;
  PEERTUBE_INSTANCES?: string;
  HIVE_NODES?: string;        // comma-separated hive api node hostnames
  DEVTO_API_BASE?: string;    // any Forem instance's /api base
}

export interface FeedDoc {
  generated_at: number;
  sources: Record<string, { ok: boolean; count: number; error?: string; fetched_at: number }>;
  records: FeedRecord[];
  mirrors?: MirrorListing[];
}

/** AP2-Intent-Mandate-shaped spend authorization: the funder's signed
 * ceiling for native postings on a single platform surface. */
export interface SpendAuth {
  authorized_by: string;
  platform: string;
  ceiling: number;
  currency: string;
  expiry: number;
  sig?: string;
}

/** Durable intent to expose one canonical Widespread market to a workforce
 * surface. Descriptors never imply that a third-party job was paid or posted. */
export interface DispatchRecord {
  id: string;
  market_id: string;
  platform: string;
  kind: "descriptor" | "native";
  state: "prepared" | "active" | "collecting" | "settled" | "closed";
  rail: "widespread" | "platform";
  spec_hash: string;
  market_url: string;
  claim_url: string;
  /** Unsigned tx the funder/oracle signs — posting or settlement calldata. */
  prepared_tx?: { to: string; data: string; chain: string; note: string };
  /** Platform-side listing/job id or posting tx hash, set via /api/dispatch/mark. */
  ref?: string;
  spend_auth?: SpendAuth;
  /** Observed deliverable kinds this surface handles — routing metadata
   * from execution history, not platform self-description. */
  capability_tags?: string[];
  /** Execution-grounded delivery score (0..1) when history exists. */
  score?: number;
  created_at: number;
  updated_at: number;
}

/** One row of GET /api/:owner/:repo/dg/oplog (snake_case over the wire). */
export interface OpLogEntry {
  seq: number;
  hash: string;
  prev_hash: string;
  kind: string;
  actor: string;
  payload: Record<string, unknown>;
  created_at: number;
}

export interface OpLogResponse {
  entries: OpLogEntry[];
}

/** Result of replaying the op-log hash chain locally. */
export interface ChainVerification {
  valid: boolean;
  checked: number;
  tip_hash: string | null;
  tip_seq: number;
  broken_at_seq: number | null;
}

/** What the ship claim asserts (subset of the dg-ship-1 payload we use). */
export interface ShipClaim {
  session_id?: string;
  tool?: string;
  commits?: string[];
  files?: number;
  ship?: boolean;
  lines_added?: number;
  lines_removed?: number;
  claimed?: {
    lines_added?: number;
    lines_removed?: number;
    files_touched?: number;
  };
  /** Worker's NEAR claimant account — where the market release pays. */
  claimant?: string;
  work_id?: string;
}

export type EvidenceSource = "forge-diff" | "upstream-patch" | "unavailable";

export interface CommitEvidence {
  sha: string;
  source: EvidenceSource;
  message: string | null;
  files: string[];
  lines_added: number;
  lines_removed: number;
  /** Truncated unified diff fed to the adjudicator (chars capped). */
  diff_excerpt: string | null;
  evidence_url: string | null;
  /** Context-insensitive diff fingerprint (patch-id) — proof for
   * derivative-work detection: a re-landed copy produces the same hash. */
  patch_fingerprint: string | null;
}

/** Claim-vs-recompute comparison shown on the dashboard + given to the LLM. */
export interface Crosscheck {
  claimed_files: number | null;
  recomputed_files: number;
  files_consistent: boolean | null;
  claimed_lines: number | null;
  recomputed_lines: number;
  lines_consistent: boolean | null;
  commits_verified: number;
  commits_total: number;
  partial: boolean;
}

/** A funded work item in the Slop.cash pool (our registry, keyed by repo). */
export interface Bounty {
  repo: string;
  amount: string;
  currency: string;
  /** Default NEAR claimant account for pools paying one receiver. */
  receiver_account: string;
  /** actor/did → NEAR account overrides for pools paying distinct contributors. */
  recipients?: Record<string, string>;
  /** Acceptance spec the adjudicator scores the evidence against. */
  spec: string;
  /** Optional hint for remote-backed repos (e.g. a github.com repo URL). */
  upstream?: string;
  work_id?: string | null;
  note?: string | null;
  /** Typed proofs a submission must supply — the human-side complement
   * to spec for non-recomputable verticals (routes claims to the panel). */
  proof_requirements?: ProofRequirement[];
  /** Work domain for non-code verticals — routes runReview to a domain pack. */
  domain?: string;
  /** Cross-surface target profile (verified via idbind when bound). */
  target?: { platform: string; handle: string };
  /** draft (default for ghostwriting) | publish (target must publish). */
  deliverable_class?: "draft" | "publish" | "resource";
  /** Funder's DID when the market is declared by a bound identity. */
  funder_did?: string;
  /** Optional watcher fee in bps of the bounty amount — paid to watchers
   *  whose sightings led to this declaration being funded. */
  sighting_bps?: number;
  /** Declared life-capacity objective (MORE Stage A) — optional. */
  capacity?: CapacityTag;
  /** Display-only floor screen hits — flag, don't censor (P6 polycentric). */
  floor_flags?: string[];
  /** Confidential market — spec text never leaves the bridge's private
   * KV; public surfaces carry domain+amount+specHash only. Deliverables
   * arrive as artifact_sealed ciphertext. */
  confidential?: boolean;
  /** Funder's x25519 pubkey (hex) — sealed-deliverable recipient. */
  funder_x25519_pubkey?: string;
  /** D3 funder-sealed spec — the bridge never holds plaintext at rest.
   *  spec_hash binds the on-chain market; spec_cid points at the sealed
   *  ciphertext on content-addressed storage; the bridge can only judge
   *  or serve reveals when the funder included spec_sealed_bridge_b64
   *  (in-request decrypt only). */
  spec_sealed?: boolean;
  spec_hash?: string;              // sha256:<64hex> — funder-computed
  spec_cid?: string;               // IPFS CID of the sealed ciphertext bundle
  reveal_endpoint?: string;        // funder-run reveal service (delegated reveals)
  spec_sealed_bridge_b64?: string; // crypto_box_seal(spec, bridge x25519) — judge-capable
  /** D3b: spec copies sealed to the oracle collective's x25519 keys —
   *  each operator decrypts its own copy (pubkey -> ciphertext). Public:
   *  sealed boxes leak nothing to anyone but the holder. */
  spec_sealed_adjudicators_b64?: Record<string, string>;
  /** The adjudicator collective — workers seal deliverable copies to
   *  these keys too (ciphertext_adjudicators_b64 in artifact_sealed). */
  adjudicator_x25519_pubkeys?: string[];
  created_at: number;
}

export interface Adjudication {
  verdict: "accept" | "reject";
  reasoning: string;
  confidence: number;
  /** Where `confidence` came from — "logprobs" is measured token mass
   * (the model can't inflate it), "self" is the model's own claim. */
  confidence_source?: "logprobs" | "self" | "aggregate";
  /** Self-reported confidence, kept alongside logprob-derived values. */
  confidence_self?: number;
  model: string;
  /** First chars of raw model output, for transparency on the dashboard. */
  raw_excerpt?: string;
  error?: string;
  /** NEAR AI Cloud provider_tee signature id — fetchable proof the exact
   * request/response bytes ran inside the model's TEE. */
  signature_id?: string;
  /** The TEE signature payload returned by GET /v1/signature/<id>. */
  tee_signature?: unknown;
  /** Byte-exact SDK verification result for the inference receipt. */
  tee_verification?: { signatureKind?: string; verified: boolean; error?: string };
  /** Ed25519 oracle verdict envelope the market contract binds on-chain. */
  oracle_verdict_sig?: string;
  /** Certified-judge provenance pins (wide-judge-cert/1). */
  cert_pin?: string;
  artifact_pin?: string;
  artifact_license?: string;
  rubric_bundle_pin?: string;
  harness_pin?: string;
  post_training_pin?: string;
  /** sha256 commitment over canonical per-seat trace objects. */
  trace_pin?: string;
  /** Aggregation mechanism and deterministic seat-selection artifact. */
  aggregation_mode?: "single" | "minority-veto" | "weighted" | "regression-corrected" | "intervention-calibrated";
  selection_ref?: string;
  /** Deterministic evidence validation summary when evidence-first output
   *  was present/required. */
  evidence_support_rate?: number;
  evidence_failures?: string[];
  /** Per-judge verdicts when the panel tier ran — recorded for
   * calibration against human-labeled outcomes. */
  panel?: { model: string; verdict: "accept" | "reject"; confidence: number;
    signature_id?: string; pick?: number; reasoning?: string;
    cert_pin?: string; artifact_pin?: string; trace_pin?: string;
    evidence_support_rate?: number;
    sanitized_spans?: number; scores?: { candidate: number; score: number; acceptable: boolean }[] }[];
  /** Minority-veto fired — verdict was escalated rather than majority-decided. */
  panel_escalated?: boolean;
  /** FP/FN-weighted panel strength (arXiv 2609.12002) after observed
   *  model×score-decile bucket calibration — a calibrated-strength signal;
   *  the minority-veto verdict itself is never softened. */
  panel_weighted?: number;
  panel_weighted_raw?: number;
  /** MORE typed contribution estimate — per-dimension delta, model-estimated
   *  and labeled as such (never presented as measured capacity). Null when
   *  the market carries no capacity tag. */
  capacity_delta?: Record<string, number> | null;
  /** Per-flourishing-dim delta estimate (all-life: human AND non-human
   *  dims; -1..1 clamped, model-labeled — RoF caveat: an estimate, never
   *  a reward function). Null when no flourishing dims were declared. */
  flourishing_delta?: Record<string, number> | null;
  /** Finding→mechanism lineage — stable source ids into SCIENCE.md
   *  (surfaced via /api/science). */
  science_refs?: string[];
  /** Floor axis: false = the work plausibly pushes a declared dimension
   *  below its floor — disqualifying regardless of spec-fit (Stage B). */
  floors_respected?: boolean;
}

/** Typed proof a market can require of submissions — the human-side
 * complement to specHash for non-recomputable verticals. */
export interface ProofRequirement {
  id: string;
  kind: "URL" | "SCREENSHOT" | "HASH" | "ATTESTATION";
  note?: string;
}

/** Settlement record — the NEAR release (executed or queued) that pays
 * the winner's claimant account. tx_hash present = on-chain confirmed. */
export interface PayoutReceipt {
  attempted: boolean;
  skipped_reason?: string;
  rail?: string;              // "near-release"
  tx_hash?: string;
  receiver?: string;          // claimant NEAR account
  amount?: string;
  currency?: string;
  market_id?: string;
  note?: string;
  error?: string;
}

/** Commit-status receipt written back to the forge (bidirectional audit). */
export interface Writeback {
  attempted: boolean;
  skipped_reason?: string;
  status_url?: string;
  error?: string;
}

export type ReviewStatus = "accepted_paid" | "accepted_unpaid" | "rejected" | "error"
  /** Full-blind spec_sealed market — the bridge holds no spec copy and
   *  cannot judge; the funder/collective adjudicates and settles via the
   *  on-chain oracle quorum. */ | "delegated"
  /** Verification itself failed on infrastructure (unreachable artifact,
   *  upstream 5xx, crossref down) — NOT a verdict on the work. Emits no
   *  negative reputation and is automatically re-reviewed on later passes;
   *  distinct from "rejected", where the evidence affirmatively failed. */
  | "unverifiable";

export interface ReviewRecord {
  /** `${owner}/${repo}:${seq}` — KV key + dashboard anchor. */
  id: string;
  repo: string;
  seq: number;
  status: ReviewStatus;
  claim: OpLogEntry;
  chain: ChainVerification;
  commits: CommitEvidence[];
  crosscheck: Crosscheck;
  bounty: Bounty | null;
  adjudication: Adjudication | null;
  /** Derivative-use proof: a later upstream commit landed the same patch
   * fingerprint — "used my code, never accepted" made checkable. */
  derivative?: { sha: string; matched: boolean } | null;
  /** Sigstore/Rekor hashedrekord attestation of the claimed commit —
   *  permanent public proof, env-gated (ATTEST_*). */
  attestation?: { uuid?: string; logIndex?: string; integratedTime?: number; skipped?: string } | null;
  payout: PayoutReceipt | null;
  writeback: Writeback | null;
  /** Forge deployment base URL this claim was reviewed against — null when
   *  the claim stream was bridge-local (generic forge, /api/claims lane). */
  forge_base?: string | null;
  /** Domain-pack validation evidence for non-code markets. */
  domain_evidence?: Record<string, unknown> | null;
  /** ERC-8004-schema reputation record emitted from this settled review. */
  reputation_8004?: unknown;
  reviewed_at: number;
}
