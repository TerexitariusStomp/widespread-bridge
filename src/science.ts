// science.ts — CANONICAL finding → mechanism → ship-state table behind
// /api/science. Every mechanism the verifier encodes carries its source;
// `shipped` marks code-present vs. dev-protocol rows. SCIENCE.md is
// GENERATED from this table by scripts/sync-surfaces.mjs — never edit it
// by hand (`npm run sync`; drift fails sync:check in CI).

export interface ScienceRow {
  id: string;
  finding: string;
  mechanism: string;
  where: string;
  source: string;
  shipped: boolean;
}

export const SCIENCE_ROWS: ScienceRow[] = [
  { id: "minority-veto", finding: "LLM judges: TPR>96% but TNR<25% — approve slop", mechanism: "minority-veto: any reject escalates, no majority rubber-stamp", where: "src/adjudicator.ts adjudicatePanel", source: "arXiv 2510.11822", shipped: true },
  { id: "diverse-roster", finding: "Naive random-N panels amplify shared bias", mechanism: "diverse-family roster + per-judge records for calibration", where: "adjudicator.ts, jcal: KV", source: "Verdict-Bench/Jury, IJISAE 2025", shipped: true },
  { id: "absolute-rubric", finding: "Pairwise prefs flip ~35% on distractor features; absolute scores ~9%", mechanism: "best-of-N ranked by absolute 0-100 rubric, never pairwise", where: "src/judge/ ABSOLUTE_RUBRIC", source: "arXiv 2504.14716", shipped: true },
  { id: "order-swap", finding: "Position bias survives most panels", mechanism: "order-swapped comparisons when unavoidable", where: "src/judge/orderSwapped", source: "position-bias literature", shipped: true },
  { id: "verbosity", finding: "Verbosity bias — length is not quality", mechanism: "observable length-vs-spec penalty", where: "src/judge/verbosityAdjust", source: "verbosity-bias literature", shipped: true },
  { id: "judge-calibration", finding: "Judge confidence uncalibrated (ECE ~0.10 -> 0.01 w/ calibration)", mechanism: "per-model rolling accuracy calibrates confidence before payout", where: "src/judge/calibratedConfidence, recordJudgeOutcome", source: "calibration literature", shipped: true },
  { id: "blind-input", finding: "Rep/identity cues bias judges", mechanism: "blind presentation strips claimant identity", where: "adjudicator.ts blindInput", source: "self-preference literature", shipped: true },
  { id: "claim-cost", finding: "Slop economics: free garbage floods queues", mechanism: "rolling last-10 FP-rate claim cost, refunded on accept", where: "src/judge/claimCost, recordOutcome", source: "HackerOne Hai Triage", shipped: true },
  { id: "dedupe", finding: "Dedupe before judges consume attention", mechanism: "content-hash + n-gram jaccard pre-check per market", where: "src/judge/dedupe", source: "Hai Triage", shipped: true },
  { id: "timeout-release", finding: "Payers can hold work hostage", mechanism: "timeout auto-release", where: "escrow contract", source: "protocol design", shipped: true },
  { id: "format-normalize", finding: "Style/format bias is the dominant judge bias (0.76-0.92 vs position <=0.04)", mechanism: "format-normalize strips prose-style features alongside blindInput", where: "src/judge/formatNormalize", source: "arXiv 2604.23178", shipped: true },
  { id: "fpfn-weighted", finding: "Capability-dependent leniency; label-free FP/FN-weighted voting tracks oracle within 0.5pp", mechanism: "panel votes weighted by online error rates, not just jcal rolling accuracy", where: "src/judge/panelVoteWeighted + recordVoteOutcome", source: "arXiv 2609.12002", shipped: true },
  { id: "kappa-gate", finding: "Exact-match overstates judge reliability; headline = Cohen's κ; test–retest >0.95 can coexist with position bias >0.10", mechanism: "adjudicator-change gate: report κ + AB/BA position-swap + ≥3 replications", where: "dev-time protocol", source: "arXiv 2606.19544 MVVP (withdrawn 2026-11; κ-reporting remains standard psychometrics)", shipped: false },
  { id: "cyclic-seat", finding: "Round-robin judge assignment cancels additive judge offsets at single-judge cost", mechanism: "claim-hash-seeded seat-to-model rotation in adjudicatePanel", where: "src/judge/cyclicSeat", source: "CyclicJudge, EMNLP 2026", shipped: true },
  { id: "multicalibration", finding: "Multicalibration bounds all bias groups incl. unknown; self-preference quantified across 20 LLMs", mechanism: "(model x score-decile) buckets shrink reported strength toward realized rates", where: "src/judge/multicalibratedScore", source: "CaLLM arXiv 2610.18108; 2604.22891", shipped: true },
  { id: "fai-7dim", finding: "Flourishing is multi-dimensional; geometric-mean over objective/subjective/tangential outperforms sums", mechanism: "flourishing_dims declarations + min-subdim bonus — never a compensating sum", where: "src/types.ts FLOURISHING_DIMS, src/outcome.ts effectiveBonusBps", source: "Gloo FAI arXiv 2507.07787", shipped: true },
  { id: "rof-noncompensatory", finding: "Reward-of-flourishing not ready as a reward function — non-compensatory aggregation required", mechanism: "flourishing_delta is a labeled estimate; the bonus pays on the least-improved dim only", where: "src/adjudicator.ts, src/outcome.ts", source: "RoF arXiv 2608.00151", shipped: true },
  { id: "survey-not-trace", finding: "Self-report surveys diverge from behavioral traces", mechanism: "evidence_kind=survey flagged human_report, downweighted, never sufficient alone", where: "src/declare.ts, src/domains/lifecapacity.ts, src/outcome.ts", source: "arXiv 2611.08510", shipped: true },
  { id: "did-independence", finding: "Attestations need independence — the paid party can't attest itself", mechanism: "attester DID verified via verifyBindProof; DID inequality vs claimant", where: "src/domains/lifecapacity.ts attestationLeg", source: "identity-tier matrix", shipped: true },
  { id: "measure-ref", finding: "Counterfactual baselines + machine re-verification beat assertion", mechanism: "declare-pinned measure_ref fetched at horizon, compared vs baseline", where: "src/outcome.ts, canister evalAuto flourishing_metric", source: "DMRV integrity criteria", shipped: true },
];
