# SCIENCE — the literature behind the mechanism

Seven passes over the design surface; each finding either hardened a
mechanism or falsified an alternative. Citations by mechanism.

## Adjudication panels

- **StableJudge** (arXiv 2610.16814, Kopiczko lineage — Dec 2026 refresh):
  learned injection defense as a *decoupled* capability — a compact
  sentry model localizes injected spans pre-scoring, trained on
  adversarially-evolving attacks; scalar scores read off the output
  distribution (our `verdictMass` logprob-mass approach independently
  implements the same "deterministic score from distribution" idea).
  Implemented as the optional `JUDGE_SENTRY_*` belt on top of the
  deterministic SPILLWAY floor — belt fails open, floor never does.
- **Judge-panel bias corrections** (in-tree from widespread-near):
  minority veto, absolute rubric, order-swap, verbosity adjustment,
  calibration, blind presentation, false-positive claim cost, dedupe.
- **Commit-reveal voting** — prevents answer-herding; implemented
  (`commitVerdict`/`revealVerdict`).
- **Canary claims** — seeded known-outcome claims flag colluding or
  drifting seats; metrics: canary precision/recall per seat.
- **Slash-on-overturn** — a verdict contradicted by dispute resolution
  loses its bond; implemented in `apply_dispute_ruling`.
- **Bond voting impossibility** (Management Science): tokens alone
  cannot be simultaneously Sybil-resistant and plutocracy-resistant —
  time commitment is the needed second instrument. Our electorate is
  bonded *operator seats*, and the governance design carries
  time-maturing weight guidance for AK's Burn Weights contribution.
- **Bittensor weight-copying** — documented fatal flaw of subjective
  validator markets: validators copy weights instead of evaluating;
  off-chain copying + collusion bypass both mitigations. Our answer is
  structural: evidence-bound verdicts + bonds + canaries + slashing,
  not score-aggregation.

## Collusion & Sybil resistance

- **arXiv 2609.24967 / 2611.30185** — cartel formation analyses;
  random-draw panels from bonded sets prevent steering (implemented:
  `openCourt` Fisher-Yates over `raw_rand`).
- **QF/RetroPGF collusion literature** — CQF Sybil profit at 1/α;
  operator collusion is the deployed-round single-point-of-trust;
  RetroPGF collusion *compounds* with repeated delegates; the
  Majoritarian Phantom analysis shows no voting rule solves
  manipulation. Conclusion baked into the protocol: verification must
  be **evidence-bound, not preference-bound**.
- **DGAF meta-study** (14 real DAOs) — median Snapshot turnout <4%:
  small bonded electorates outperform mass-token electorates on
  decision quality; conviction voting's time-accumulation is the right
  upstream pattern.

## Temporal commitments (LCP import)

- **Living Commitments Protocol** (wasabinetwork, Apache-2.0) — health
  FSM (AwaitingEvidence→Healthy→AtRisk→Breached + Challenged/Recovered),
  epoch-gated tranches, per-epoch challenge windows, receipt recovery,
  bounded payout adapter. Ported in-canister; our timers self-drive
  (LCP needed external pokes); disputes go to the juror pool, not a
  single arbiter.
- **TEE/outlayer reports** — accepted only as *one* evidence leg, never
  alone (telemetry-spoof research).

## Tokenomics (AKK scope)

- **"Would Friedman Burn your Tokens?"** — fee-burning only improves
  outcomes when usage growth stays below economic activity (r > γ).
  Design rule: sinks must be **usage-driven** (adjudication bonds,
  allocation power, settlement rail) — burn theatrics alone don't pay.
- **Fixed-supply critique** (control-theory literature) — fixed supply
  is wrong for infrastructure chains paying validators forever; the
  canister-chain sidesteps it: security is rented in cycles, not paid
  in AKK emissions, so the 21M cap keeps its narrative without the
  incentive failure.
- **Multiple-SSP shared security** — fragmented shared security
  degrades to weakest-link attacks; canister-chain inherits ICP's
  *unified* subnet security — strictly better than restaked models.
- **Tullock r=1 fairness** — miner exits raise everyone else's win
  probability; small burns keep positive EV. Self-correcting
  participation (documented in the AKK attractiveness analysis).

## Token due-diligence (regnet-eval)

- **Rug-pull SoK** — contract screening works as an evidence leg
  (CRPWarner 91.8% precision, RPHunter 95.3%) but detection collapses
  to ~31% on compound attacks → auto legs carry confidence labels and
  feed jurors, never standalone verdicts. Heuristic risk rubric
  adopted: selfdestruct/delegatecall/unrestricted-mint flags.

## In-chain computation (L3 programmability)

- **wasmi fuel = gas** — Substrate's actual integration (PR #14084)
  shows fuel↔weight sync; rwasm proves deterministic reduced-ISA
  interpretation; interpreter-over-JIT chosen for attack-surface
  reasons that fit in-canister exactly. **Determinism boundary =
  imports only**: our evaluators get zero host functions.
- Implemented: `pinned_wasm` oracle seats run wasmi evaluators
  in-canister under fuel metering — the L3 substrate proven at seat
  scale before any chain-level deploy path.

## Guarantees

- **Guarantee closure** — verdict and release provably in one canister
  update; no intermediate state where evidence is accepted but
  settlement can't fire (structural: `release`/`apply_dispute_ruling`
  are atomic updates).
- **x402 facilitator Tamarin analysis** — 18 principles; the
  verdict-bound release is the only custodial-free shape satisfying
  delivery-guarantee + non-custody simultaneously.
- **Deposit confirmation** — ≥2-source agreement before escrow credit
  (the consensus-vs-forgery rule: boundary nodes can censor, never
  forge; single-source RPC responses are rejectable).
