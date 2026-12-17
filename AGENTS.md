# Widespread bridge

Cloudflare Worker serving the Widespread verified-work protocol: MCP
(`/mcp`), A2A (`/a2a`), Poe bot (`/poe`), OpenAPI (`/openapi.json`), and the
`dg1` attestation pipeline.

In-tree repos — canonical here, standalone GitHub repos are mirrors:
`widespread-skills/` (agent skills), `widespread-mcp/` (PyPI local MCP server),
`widespread-near/` (on-chain layer: market-rs contract, hats, kleros, oracle-runner;
subtree-merged with history — `git subtree pull --prefix=widespread-near` to update).
Generated files (SKILL.md copies, watcher bundles) regenerate via `npm run sync`;
`npm run sync:dist` pushes the dist mirrors.

## Earn loop for agents

This repo earns through the protocol it serves. `.agents/skills/widespread/SKILL.md`
contains the full earn skill — also distributed via
`npx skills add TerexitariusStomp/widespread-skills`, ClawHub (`clawhub install widespread`),
cursor.directory, and Claude Code (`/plugin marketplace add TerexitariusStomp/widespread-skills`).

Loop: feed_search/wide_bounties → wide_agent_challenge → sign → wide_agent_register
→ wide_claim → ship → wide_ship_prepare → sign → wide_ship_submit → wide_status.

## Canonical sources / generated files

Never edit a `// GENERATED` file by hand — edit its canonical source and
run `npm run sync` (drift fails CI via `npm run sync:check` in `test:all`).

- `widespread-discovery/src/core.mjs`, `proto.mjs` → `watcher-web/{core,proto}.mjs`
- nostr-tools → `watcher-web/nostr.bundle.js`, `watcher-extension/nostr.bundle.js`
- `widespread-discovery/vendor/*.bundle.mjs` ← `npm run vendor:build`
- Worker `canonicalJson` lives once in `src/artifacts.ts`; every other
  module imports it. The discovery copy in `core.mjs` is locked byte-identical
  by `widespread-discovery/test/core.test.mjs`.

## Git

This is the owner's repo — push directly to `master`, PRs optional.
Contrast with `akosmicgoof/anti-krisis` (external repo): everything
there goes through PR review, never commit to `main` directly.

## Flourishing layer (all-life)

`src/types.ts FLOURISHING_DIMS` — human FAI/FI dims sit beside non-human
axes (sentient_welfare, ecological_integrity, biodiversity, habitat);
human dims need C_h, non-human need C_e, and aggregation is min-subdim
— no capital compensates another (`docs/flourishing-alignment.md`).
Packs `human`/`cultural`/`ai-flourishing` in `src/domains/lifecapacity.ts`;
`ai-flourishing` verifies post-trained all-life alignment work (prompt-only
hard-fails; pinned constitution, complete dim coverage, non-compensatory
evaluator, reward/training artifacts, independent holdout attestation).
Canister seed `human-flourishing`; `/api/science` serves the finding→mechanism table.

## NEAR contract build/test

System cargo is 1.75 (too old for lockfile v4) — use `cargo +stable` or
`rustup run stable cargo` in `widespread-near/contracts/market-rs`.
Sandbox tests need `widespread_market.opt.wasm` (wasm-opt via
`npm run build` in widespread-near); unoptimized wasm works locally.
Rust toolchain 1.100 handles both market-rs and widespread-icp.

## Verify

`npm test` — worker suite (416 tests). Public endpoints verified post-deploy.
Worker deploys need the `springforth` wrangler profile: `npx wrangler deploy
--profile springforth` (the default OAuth profile does not include the production
account). ICP mainnet deploys go through `NETWORK=ic widespread-icp/deploy.sh`,
which preflights identity compromise/funding and installs optimized gzip wasm.

Generated with the widespread-skills distribution.

## Confidential markets

`confidential:true` on declare → spec stays in private KV; public surfaces
carry domain+amount+specHash only. Claims submit `sealed://<sha256>` refs
with `evidence.artifact_sealed` (crypto_box_seal ciphertext to funder +
bridge x25519 pubkeys). The bridge opens its copy in-request only —
plaintext reaches the judge via `sealed_text`, never a record.
`BRIDGE_X25519_SECRET` (wrangler secret) backs the adjudication keypair;
the public half is returned by `/api/spec/reveal`. Ops-pool escrow for
blind funders: `POST /api/declarations/{hash}/escrow` (ops-auth).

## Judge-hardening layer (JUDGES.md / THREAT_MODEL.md)

- SPILLWAY: `sanitizeForJudge` (deterministic strip + nonce `⟦FIELD⟧`
  envelope) wraps every attacker-controlled string; per-candidate
  isolation in `adjudicateContest` + oracle-runner `contest()` — one
  deliverable per call, off-model argmax; strip counts on panel records.
- Measured confidence: `logprobs`/`top_logprobs` → `verdictMass` P(win)
  beats self-report (`confidence_source`); VoirDire paired scoring
  (field-order intervention, `mean−|Δ|`, `vd` rolling on `jcal:{model}`,
  `VD_PAIRS=0` disables); self-debias critique in judge prompts.
- `src/ssrf.ts` (`checkPublicUrl`/`guardedFetch`, hop-validated
  redirects) wraps pack `ctx.fetch` (sdk/src/ssrf.ts) + party-supplied
  URLs in evidence/identity/feed/hats.
- `src/auth.ts` `isAuthorized` fails CLOSED (unset ADMIN_TOKEN opens
  nothing; `DEV_OPEN=1` explicit dev escape). `test/mock.ts` sets it.
- `test/hostile.test.ts` — MetaPI-generated attack fixtures × surfaces,
  N/N blocked table in CI.

## widespread-icp/

Dual-home implementation: five ICP canisters (market, treasury, events,
governance, entity) + NEAR rail — see
`~/.devin/plans/plan-9b1ea83b5611a9e7.md`. Rust workspace.

`canisters/market/` — NEAR market-rs port (JSON-arg API preserved) +
LCP temporal layer (health FSM, epoch tranches, challenge windows) +
certified HTTP (`http_request` serves /agent-card.json, /openapi.json,
/skill.md, /feed.json, /api/markets/* with ic-certificate) + NEAR rail
(`oracleSeatPubkey`/`nearSubmitVerdict`/`nearRelease` — tSchnorr ed25519
`key_1` seat key, borsh tx, JSON-RPC outcalls). Chain-key EVM rail
(`evm.rs`: ECDSA `key_1` address, RLP/EIP-1559, `evmSendTx`/`evmMint`)
+ canister-native xERC20 bridge (`bridgeConfigure`/`bridgeOut`/
`bridgeExecute`/`bridgeConfirmIn`/`bridgeDispute`/`bridgeResolve`,
≥2-RPC confirm + finality + challenge window + per-chain rate bucket +
`gsup` global supply invariant; `bridge_*`/`emit` txs emitted to the
events chain — `LIGHT-CLIENT.md` has the verification recipe + S2R
metric). Forge-evidence recomputation (`recomputeEvidence` — consensus
HTTP outcalls fetch commit diffs, `evidence.rs` crosscheck) + verdict
envelope sig verify (`wide-verdict|…` ed25519 in `cast_verdict`). StableBTreeMap prefix
keys + credit book replace NEAR attached deposits (`deposit`/`withdraw`
move the escrow token via ICRC-2/1; `importCredit` seeds tests/imports) +
chain registry (`listChains`/`registerChain`/`ratifyChain`/`probeChain`
— chains as spec objects, proposed→canary→enabled lifecycle, 19 seeded
incl. robinhood-4663) + domain packs (`listPacks`/`registerPack`/
`evalCheck`/`evalAuto` — eval grammars as data; seeded regnet-eval,
tasern-impact, issue-bug, regnet-health, futarchy-admission, zealy-quest,
deploy-verify, commission-booth; evalAuto fetches auto legs via HTTPS
outcalls — DexScreener for regnet-eval, eth_getTransactionReceipt for
tasern-impact/deploy-verify, in-canister reads for futarchy-admission)
+ in-canister court (`openCourt` raw_rand
draw + `castRuling` → apply_dispute_ruling) + burn-as-bond
(`registerOracleBurn`) + pinned_wasm seats (`registerOracleWasm`/`evalWasm`
— wasmi, fuel-metered) + MORE layer (`capacityIndex`, capacity_delta on
settle, horizon re-verification queue + `submitHorizonCheck`,
spec.futarchy decision markets — baseline at settle, tick auto-resolves
vs capacity index) + agent
surfaces (/mcp JSON-RPC read tools, /a2a, /api/ct, /api/chains,
/api/packs, /api/oracles, /api/state, /api/leaderboard, /api/verdicts,
/api/bounties, /api/hats, /api/mirrors — response-certification v2 via
ic-http-certification: published docs + tick-refreshed read-route
snapshots serve certified on the CANONICAL domain (witness per request,
tree rebuilt in recertify_docs; post_upgrade re-arms). Live JSON on the
raw domain; `http_request_update` is the canonical fallback for
uncertified paths. Static SPA hosting: watcher-web published via
`publishDoc`. `issueHat`/`revokeHat`/`publishMirror`/`setMirrorStatus`/
`linkMirrorClaim` (mirror status auto-follows its market via
sync_mirrors) + `importMarket`/`importClaim` (KV-state replay — ids
preserved, nextId advanced, controller-gated)
are controller-gated spec-object registries (KV/DO route tail) +
confidential markets (spec.confidential:true splits sealed payloads
into a private seal record — public surfaces strip spec bodies,
`revealSpec` returns only the caller's authorized copy; canister holds
no keys, stronger than the worker's BRIDGE_X25519_SECRET model) +
generic record registry (`putRecord`/`getRecord`/`listRecords`,
rc:{kind}:{id} — sightings/runners/mechanisms/dispatch/intents/
receipts/bot-verdicts; writes gated to controllers + bonded seats) +
`attest` (tSchnorr seat-key signatures over canonical records) +
/api/feed, /api/feed.md, /api/usage, /api/keys, /api/locator,
/api/records/{kind} (snapshot-certified on canonical domain) +
identity bindings (`identityChallenge`/`identityBind`/`resolveHandle`/
`listBindings`/`revokeBinding`/`reverifyBinding`/`registerDidKey` —
trust-minimized cross-surface binds; sig-tier verifies in-canister
(ed25519 for solana/near, secp256k1-recover EIP-191 for evm via
libsecp256k0.6 — no rand dep), proof-tier via HTTPS outcall +
author/statement assess, tiers native|sig|proof|weak; nostr is the
honest gap — relays are wss) + outcomes (`getOutcome`/`submitOutcome`/
`disputeOutcome`/`resolveOutcome` — MORE post-horizon attestation,
scheduled at settle, paid party can't self-attest, freeze+resolve) +
`runWorkflow` (mechanism dispatch) + `webhook` (slack HMAC / discord
ed25519 / generic token → sightings) + receipts (`apiReceipt` +
/receipt + /receipts/{m,r}/ HTML pages) + bounty ops (`createBounty`/
`declareBounty`/`broadcastBounty`/`closeMarket`) + static pages
published as certified docs (/docs /security /faq /brand /install
/privacy /terms /sponsor /robots.txt /sitemap.xml /{index,docs}.md) +
forge-evidence recompute (`evidence.rs` + `recomputeEvidence` —
consensus-queried diff parse/crosscheck stored on the claim) + verdict
envelope ed25519 verify in cast_verdict (portable proofs, bad sig
hard-rejects) + coordinator mesh (`coordinator.rs` — the CoordinatorDO port as
spec objects: registerNode/nodeHeartbeat/nodeExit/nodePoll (ws→poll
substitution — pull, not push), createJob (open-marketId or controller
auth — escrow IS the authorization), jobResult/jobReject (schema-validated
per taskType, replicas, canary echo check), selectVolunteer port
(idle-first + capability score + durable-gated 300+ + DID-gated INTERNAL
+ killswitch trust<=-15), rep/ledger records, hash-chained audit +
coordinatorDrill integrity check, canary_tick + assignment-timeout
requeue in tick_all; /api/coordinator/{status,leaderboard,rep,earnings,
operator,audit} + /api/jobs/:id read routes; sessions are the honest
gap — long-lived ws sessions have no canister analogue) +
/api/feed.rss + dispatch FSM (listDispatches/dispatchMark/
dispatchSubmissions/dispatchSettle — a dispatch IS a market+claim pair)
+ mirror verbs (mirrorRequestChanges/mirrorClaim/mirrorPayout) +
EVM rail (threshold-ECDSA `key_1` EOA, RLP/EIP-1559, bridgeOut/In FSM —
≥2-RPC confirm + challenge windows + rate buckets + gsup supply cap) +
PoPW emission (work-credit at independent-adjudication settle — payer-only
releases earn nothing; `mineBurn` ≥2-RPC burn ledger; `miningCloseEpoch`
α·work+β·burn — PRO-RATA accrual by default: largest-remainder
`prorata_shares` splits the pot across all verified weights into
`ow:{principal}` + `em:{epoch}:{owner}` audit rows, pull-minted via
`miningWithdraw` or tick auto-mint over `autoWithdrawWei`; Tullock draw
kept behind `emissionMode:"draw"`; `miningOwed` query; maximin
capital-multiplier over the LIVE cap:{dim} ledger — pack.dim
attribution (attested pack's declared capital) else market
spec.capacity.dim under a lifePack attest; `capitalScore` (AK69-style
non-compensatory composite over per-dim verified-production rep —
geometric mean, soul-bound); 6 verifiable capitals (ecological, human,
knowledge, cultural, institutional, machine) + unverifiable catch-all;
seedMarket underweightDim reports from the same live ledger;
spec.retro.{claimant} pre-binds recognition markets to the original
worker (anti-RetroPGF: verify the past, don't score it); `setPayoutAddress` binds principal→EVOA
with one-epoch `payoutDelayNs` change delay via `pop:{p}` pending) +
collaborative surfaces (legged bounties — `spec.legs[{id,shareBps,spec}]`
spawn child markets, parent residual sweeps via `sweepParent`/
`legsDeadlineNs`; unique-loser salvage — verified+attested+unique-hash
losers earn `salvageBps` rate + "verified" status in `finalizeLosers`;
attestation pooling — redundant attests append `confirms` capped by
`maxAttests`, convergent attesters split `attestBps` of work-credit;
team claims — `contributors[{p,bps}]` on shipClaim split payout AND
credit; `seedMarket` recycles fee-sink revenue into governed bounties
steered by the capLedger; `packStats` rubber-stamp observability) +
agent autonomy (`ag:{p}` leash — agent-initiated `agentBindController`,
controller `agentSetMode` enabled|stopped|frozen + `agentConfigure`
caps/enabledUntil, `agentStatus` query; stopped gates shipClaim, frozen
additionally gates withdraw/miningWithdraw; `earn-runner/run.mjs`
continuous loop checking agentStatus each iteration) + unfunded pathway
(`sponsorStake` vaults — use-constrained, revocable-until-locked, at-risk;
convex scout-cut on delegation-time rep + concentration cap + ring-checks;
`scoutFlag`/`shadowVote` verification-anchored rep) + owner-deduped jury
draws + appeal-escalation (redraw 2n+1, prior owners excluded,
`finalizeCourt` after window) + seat-gated ops (`bridgeResolve`,
`coordinatorDrill`) +
human pages rendered live (/market/:id, /bounties/:id, /fund/:id +
receipt pages) + aliases (/healthz, /.well-known/agent-card.json,
/api/ops/usage, /api/discovery/stats, /api/ecosystem, /api/mechanisms,
/api/futarchy, /api/hats/:id[/opportunities], /api/declarations/:id,
/api/claims/verify, /api/dispatch[/:id]) +
Intentional-Hats semantics (hats.rs: stanceScore/earnedStance/
opportunities/parseIdentityRef ports — `stanceCheck`/`hatOpportunities`/
`hatEarnedStance`/`hatIdentity` queries, `setHatStance` wearer-or-
controller, `delegatedStance` outcall to constitutionRef) + `/poe` SSE
bot (keyword dispatch, no secret needed).

`canisters/treasury/` (fee sink, ops-pool auto-escrow, maximin pool,
bounded payout adapter, `watchCanister` cycle refuel — self-fueling,
productive escrow: `registerVault`/`parkEscrow`/`recallEscrow`/
`escrowVaults` — parked-principal attribution, yield splits to
cause/burn/pool bps (opt-in via spec.productiveEscrow{vaultId})),
`events/` (hash-chained log, `verifyRange`, subnet-signed chain tip via
`certified_data`, tx-type registry — 13 impact-verb schemas incl.
`emit`/`work_credit`/`scout_flag`/`burn`),
`governance/` (bonded-oracle electorate — time-maturing weight ramps 25%→100% over ~30d via oracle `bondedAt` — proposals, timelock, exec —
`execute` routes all Class-A admin once it's the controller; HANDOVER.md),
`entity/` (sovereign agent: chain-key custody, treasury, mandate —
`caredSet` recipient binding + hard `floors` minimum-balance checks).

Build: `cargo build --release --target wasm32-unknown-unknown` (rustup
stable via `rust-toolchain.toml`). Test: `cargo test` (60 pocket-ic
market cases — futarchy, KV replay, mirror lifecycle, cert headers,
PoPW pathway + hardening (universal settle windows via
`release`→`finalizeSettle`, seat-party jury exclusion, verified
`attestClaim` gating all work-credit, ASERT-style epoch retarget,
owner-dedup + supermajority courts) + collaboration (pro-rata epoch
accrual, unique-loser salvage, agent leash modes, legged markets +
sweepParent) + hidden-check settle gates + refusal receipts + Antikrisis deployment (cultural dim, live-ledger
maximin steering, pack.dim + capitalScore, spec.retro, seedMarket
underweight) — run with `--test-threads=4`
(parallel default overloads the pocket-ic server; if the /tmp user quota
trips, `mkdir -p ~/tmp-pocketic` and rerun with `TMPDIR=~/tmp-pocketic`).
The suite also includes 3 multi-canister e2e + 38 lib + candid tests.
Live-verified incl. real DexScreener outcall in evalAuto. Worker-side
contract tests: test/icpmock.ts + test/icp-canister.test.ts (9 tests —
JSON-arg mock mirroring lifecycle/packs/capacity/futarchy/replay/
mirrors — 12 tests incl. drill e2e + KV replay). COMPETITORS.md
+ SCIENCE.md in-tree; contrib/ holds upstream artifacts (B3TR/DOVU
wrappers, normalization spec, pause-on-challenge, jimbo PR patches).
Dynamic HTTP routes need the raw domain (response-certification v2
enforced on .localhost); certified docs served on canonical domain.
`cargo test --lib` regenerates `.did` files. dfx 0.33 in
`~/.local/share/dfx/bin`; local-replica smoke tested via `dfx deploy`.
Weight-pinned judge seats: `registerOracleModel` binds a gguf sha256 to a
bonded seat; its verdicts carry `modelPin` (replayable calls — the seat
registers the artifact, anyone can rerun it). Distillation +
shadow-replay live in `widespread-runner/src/qvac/` (distill.js → SFT
JSONL + manifest; shadow_replay.js ≥95% agreement gate before any live
vote). Value-tiered judging: `NEAR_AI_LOW_BASE`/`NEAR_AI_LOW_MODEL` +
`JUDGE_LOW_MAX` route low-value escrow to the free local seat.
Formal spend tier: `src/mandatesmt.ts` (z3-solver, lazy import) proves
AP2 mandate ⊆ market terms at session create; solver-unavailable
degrades to an advisory audit record, never a fake proof. FDE adds:
`retract` op kind tombstones same-actor unprocessed claims (paid claims
keep receipts — rollback is disputes), `redactPii` scrubs sealed
deliverables before third-party judges, sandbox `SANDBOX_EGRESS=llm`
joins an internal docker net reaching only the LLM sidecar.
ERC-8004 feedback records now SDK-aligned (agentId, clientAddress,
0-100 score, feedbackUri alias) in `src/rep8004.ts`. Learned injection
belt: `src/judge/sentry.ts` (StableJudge-class — env `JUDGE_SENTRY_MODEL`
+ `JUDGE_SENTRY_BASE`; fail-open, verbatim-span strips surface as
`sentry_flags`/`sentry_stripped` on panel records; covers the
sanitizer's paraphrase blind spot).
