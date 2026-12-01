# Science — finding → mechanism

Current research the verifier encodes (sources cited):

| Finding | Mechanism | Where |
|---|---|---|
| LLM judges: TPR>96% but TNR<25% — approve slop (arXiv 2510.11822) | minority-veto: any "reject" escalates, no majority rubber-stamp | `src/adjudicator.ts` adjudicatePanel |
| Naive random-N panels amplify shared bias (Verdict-Bench/Jury, IJISAE 2025) | diverse-family roster + per-judge records for calibration | adjudicator.ts, `jcal:` KV |
| Pairwise prefs flip ~35% on distractor features; absolute scores ~9% (arXiv 2504.14716) | best-of-N ranked by absolute 0–100 rubric, never pairwise | `src/judge/` ABSOLUTE_RUBRIC |
| Position bias survives most panels | order-swapped comparisons when unavoidable | `src/judge/orderSwapped` |
| Verbosity bias — length ≠ quality | observable length-vs-spec penalty | `src/judge/verbosityAdjust` |
| Judge confidence uncalibrated (ECE ~0.10 → 0.01 w/ calibration) | per-model rolling accuracy → calibrated confidence before payout | `src/judge/calibratedConfidence`, `recordJudgeOutcome` |
| Rep/identity cues bias judges | blind presentation strips claimant identity | `adjudicator.ts blindInput` |
| Slop economics: free garbage floods queues (HackerOne Hai Triage lesson) | rolling last-10 FP-rate claim cost, refunded on accept — no blanket bond, reinsertion via window | `src/judge/claimCost`, `recordOutcome` |
| Dedupe before judges consume attention (Hai Triage) | content-hash + n-gram jaccard pre-check per market | `src/judge/dedupe` |
| Payers can hold work hostage | timeout auto-release (design: contract) | escrow contract |
| Style/format bias is the dominant judge bias (0.76–0.92 across 4 families; position ≤0.04) (arXiv 2604.23178) | format-normalize presentation alongside `blindInput` — strip prose-style features, not just identity | `src/judge/formatNormalize` — applied to claimant prose surfaces in `buildPrompt` (shipped) |
| Capability-dependent leniency: stronger examinees get more lenient verdicts (r≥0.83); label-free FP/FN-weighted voting tracks oracle within 0.5pp (arXiv 2609.12002) | weight panel votes by online error rates, not just `jcal:` rolling accuracy | `src/judge/panelVoteWeighted` + `recordVoteOutcome` (smoothed TPR/TNR per class; shipped in `adjudicatePanel`) |
| Exact-match overstates judge reliability; headline = Cohen's κ; test–retest >0.95 can coexist with position bias >0.10 (arXiv 2606.19544 MVVP) | adjudicator-change gate: report κ + AB/BA position-swap + ≥3 replications | dev-time protocol |
| Round-robin judge assignment cancels additive judge offsets at single-judge cost (CyclicJudge, EMNLP 2026) | rotate judges across markets when panel budget is fixed | `src/judge/cyclicSeat` — claim-hash-seeded seat→model rotation in `adjudicatePanel` (shipped) |
| Multicalibration bounds all bias groups incl. unknown (CaLLM, arXiv 2610.18108); self-preference bias quantified across 20 LLMs (arXiv 2604.22891) | post-hoc calibration candidate; no same-family majority on panels | `src/judge/multicalibratedScore` — (model × score-decile) buckets shrink reported strength toward realized rates (shipped) |

| Flourishing is multi-dimensional; geometric-mean over objective/subjective/tangential beats sums (Gloo FAI, arXiv 2507.07787) | `FLOURISHING_DIMS` declarations + min-subdim outcome bonus — all-life: human AND non-human dims, never a compensating sum | `src/types.ts`, `src/outcome.ts effectiveBonusBps` |
| RoF "not ready as reward function" — non-compensatory required (arXiv 2608.00151) | `flourishing_delta` is a labeled model estimate feeding the bonus only, never the verdict | `src/adjudicator.ts`, `src/outcome.ts` |
| Self-report surveys diverge from behavioral traces (arXiv 2611.08510) | `evidence_kind=survey` → `human_report` flag, half-cap, never sufficient alone | `src/declare.ts`, `src/domains/lifecapacity.ts`, `src/outcome.ts` |
| Attestations need independence — the paid party can't attest itself | attester DID verified via `verifyBindProof`; DID inequality vs claimant | `src/domains/lifecapacity.ts attestationLeg` |
| Counterfactual baselines + machine re-verification beat assertion (DMRV criteria) | declare-pinned `measure_ref` fetched at horizon, compared vs baseline | `src/outcome.ts`, canister `evalAuto` `flourishing_metric` leg |

Domain packs implement the domain-pack-v1 contract: resolve → bind-identity →
prove-work → bind-spec (`src/domains/`).
