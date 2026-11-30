# COMPETITORS — the surpass matrix

Widespread is a verified-commitment protocol: escrowed markets where funds
release only on evidence-bound, quorum-verified verdicts — with bonded-juror
disputes, sovereign entity agents, certified multi-chain settlement, and a
life-capacity objective function. No competitor covers more than two of
those axes. Per-cohort:

| Cohort | Examples | Their ceiling | Our surpass |
|---|---|---|---|
| Work markets | Algora, Opire, Bountycaster, Zealy, WURK | Siloed reputation, custodial escrow, funder adjudication | Zero-gas claims, on-chain verdicts, portable dimensional reputation, evidence-bound panels |
| Decentralized work/AI networks | Bittensor, Allora, Olas, Gensyn, Akash | Operator-held keys, trusted relayers for web2, digital-commodity-only, validator infra burden | Chain-key oracle (no held keys), on-chain web2 evidence via outcalls, arbitrary+physical work, zero-infra canister seats, canary/collusion science |
| Prediction/resolution | Polymarket, UMA, Azuro | Resolve outcomes, never verify work; no fulfillment evidence layer | Same resolution machinery + evidence-verified fulfillment + domain packs for physical predicates |
| Arbitration/courts | Kleros | Disputes only, no escrow/settlement/work layer; no sealed evidence | Disputes inside settlement + vetKey-sealed evidence + science-graded panels (minority veto, calibration, canaries) + in-canister `rule()` court draw via consensus VRF |
| Impact/carbon/MRV | Regen, Toucan, KlimaDAO, hypercerts, Verra-class registries | Ex-post claims, registry audits, no delivery verification, paid-attester bias | Floor gates at declare-time, two-stage escrow, attester-independence weighting, DMRV packs, maximin allocation = objective function |
| Agent-economy infra | Virtuals, Olas, ASI/Fetch | Agent registries + marketplaces; agents are contracts someone owns | Sovereign entity canisters — agents nobody can rug, holding their own keys/treasury/mandate |
| Bridges / chain abstraction | LayerZero, Wormhole, Axelar, LI.FI, Across, THORChain, NEAR Intents | Bridge contracts = exploit surface; curated chain lists; value transfer without work verification | Threshold-signed *native* txs — no bridge contract to hack; permissionless chain_registry (canary-proven, not curated); value movement unified with evidence-verified settlement |
| Agent payment rails | Coinbase x402 facilitators, Skyfire, Catena | Payment rail only — no delivery verification, no dispute path, no reputation | x402-shaped payment **with** verdict-bound release + disputes + dimensional reputation — payment and proof in one primitive |
| Recurring obligations / streaming escrow | LCP (wasabinetwork), Sablier, Superfluid, Hedgey, Request Network | Streams/tranches without evidence-verified fulfillment; LCP verifies but single-chain, single-arbiter disputes, TEE-only evaluators, no sovereign sponsors | Temporal state machine in-canister + self-driving timers + bonded-juror disputes + LLM **and** pinned-WASM seats + sovereign entity sponsors + multi-rail settlement — absorbs LCP's strengths via interop (`lcp-health` pack, entity sponsorship on the NEAR rail) |
| Reputation/attestation | EAS, Gitcoin Passport, Karma3 | Self-issued/counter-signed attestation schemas, no evidence linkage | Attestations bound to recomputed evidence + quorum verdicts; dimensional ΔC, not flat scores |
| Custodial work/commerce platforms | Upwork, Fiverr, PayPal/Stripe escrow, Visa/Mastercard agent-pay | Custodial, KYC-gated, fiat-siloed, platform-controlled disputes, ~10–20% fees | Fiat-reachable *without* custody (ramps as swappable inputs), any-chain payout, quorum-verified delivery + disputes, settlement-only fee |
| Regen capital formation / public-goods funding | Anti Krisis (PoB), Gitcoin QF/Allo, Octant, Giveth, Commons Stack, Greenpill | Capital formation decoupled from evidence of work — legitimacy by token-vote; QF measures popularity; conviction voting measures conviction; no dispute/clawback surface with teeth | Capital formation **bound to evidence-verified delivery**: funds release only on quorum-verified work; bonded-juror disputes + slash-on-overturn; maximin objective steers allocation; admission/health evals as verifiable markets, not governance discretion |

## The ICP capability moat

What none of them can replicate without reintroducing operators:

| Capability | Unlock |
|---|---|
| Chain-key signatures (tSchnorr/tECDSA) | Oracle key lives in subnet consensus — **no operator holds any key** |
| HTTPS outcalls | Canister fetches forge evidence itself — verification moves on-chain |
| vetKeys | Confidential markets + sealed evidence, zero at-rest plaintext keys |
| Chain fusion | Native payout to BTC/ETH/SOL/NEAR — no bridges, no wraps |
| Reverse gas | Zero-account *and* zero-fee claims |
| Certified responses | Every API reply subnet-signed — edges/CDNs are untrusted by construction; a hostile edge can delay, never lie |
| Canister HTTP + timers | API + cron + frontend on-chain; endpoint = canister id |

## Ecosystem position

Anti Krisis and tasern.quest are **complements, not cohort members** —
their accountability gap is our product (their community named it in AK's
launch thread). The AKK canister-chain extends this: a blockchain whose
state is verified real-world impact, on our settlement layer.

**Unified claim**: evidence-verified settlement (one-shot + temporal) +
sovereign entities + zero-operator adjudication + a life-capacity
objective function + permissionless discovery + custody-free multi-chain
+ fiat reach. Each rival has at most two.
