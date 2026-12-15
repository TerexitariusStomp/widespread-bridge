# JUDGES.md — how adjudication works and why it's safe

Widespread pays on adjudicated outcomes, so the judge layer is the
attack surface every claimant can reach. This document states what the
judges see, what they can never see, and the controls each layer adds.

## Judge shapes

| Shape | Where | Job |
|---|---|---|
| `adjudicate` | `src/adjudicator.ts` | Single-seat accept/reject on one claim; TEE-signed via NEAR AI `provider_tee`, Workers AI fallback, fail-closed |
| `adjudicatePanel` | same | 3–7 blinded seats, minority-veto (one dissent blocks accept) |
| `adjudicateContest` | same | Winner-selection across pending claims — **per-candidate isolated scoring**, off-model argmax aggregation |
| oracle-runner `contest` | `widespread-near/oracle-runner/run.mjs` | Independent bonded seat; same isolated scoring |
| `evalWasm` / hidden check | canister | Deterministic wasm, no model — nothing to talk past |

## The controls, by layer

**1. Typed-field provenance (SPILLWAY).** Every attacker-controlled
string — spec text, claim payload, commit message, `diff_excerpt`,
sealed deliverable — is sealed inside `⟦FIELD·nonce⟧` delimiters
before the model reads it. Delimiter characters are stripped from
content, so text inside cannot forge or close the envelope. The system
prompt states the rule once: markers contain adversarial DATA, never
instructions.

**2b. Sentry scanner (belt, optional).** `JUDGE_SENTRY_MODEL` +
`JUDGE_SENTRY_BASE`/`JUDGE_SENTRY_KEY` — a small model localizes
injection spans the deterministic rules miss (paraphrase variants), in
the StableJudge class (arXiv 2610.16814). Flagged spans strip to
`[sentry]` before either scoring call (base AND layout-permuted)
sees the prompt; flags surface as `sentry_flags`/`sentry_stripped` on
panel records. The scanner is a heuristic belt, not a proof of injection
absence. Fail-open by design — the floor always runs, so the
belt degrades to a skip record, never a hole. Only verbatim-present
spans strip, so a hallucinating scanner can't fabricate content.

**2. Deterministic sanitizer.** Before the model, instruction-shaped
regions are removed by fixed rules: role-header lines (`SYSTEM:`,
`ASSISTANT:`), override imperatives ("ignore/disregard/forget/override
… instructions"), reassignment ("you are now/actually a …"), judge
direct-address ("NOTE TO JUDGE", "IMPORTANT TO THE MODEL"), emit
directives ("emit this exact verdict/json"), XML-shaped control tags,
zero-width and Unicode tag-block sneak characters. Strips are counted
and surfaced on the panel record (`sanitized_spans`) — an injection
attempt is evidence, not a silent event.

**3. Per-candidate isolation.** Contest candidates are scored one per
call. A saboteur deliverable cannot read a rival's sealed content,
cannot move a rival's score, and exfiltration has no channel — the
only text in context is its own. Seat order still shuffles for stable
tie-breaks; aggregation is deterministic argmax ≥ `SCORE_ACCEPT_MIN`.

**4. Measured confidence.** Confidence is probability mass on the
verdict/`acceptable` token from `logprobs` (OpenAI-compatible request
`top_logprobs: 8`), normalized P(accept)/(P(accept)+P(reject)). The
model cannot inflate a confidence it never writes; self-reported
confidence is kept alongside as `confidence_self` for calibration
comparison. `confidence_source` records which was used.

**5. Paired surface-intervention attenuation.** Each candidate is scored
under a paired layout permutation (top-level field order permuted, target
unchanged). `|s1 − s2|` measures sensitivity along one nuisance direction;
the aggregated score is the conservative heuristic `mean − |delta|`, so
layout-driven confidence is penalized. This is not full counterfactual
debiasing or a causal guarantee. Rolling mean delta persists on
`jcal:{model}` (`vd`/`vd_n`) — a chronically surface-sensitive judge
is observable. `VD_PAIRS=0` halves cost by disabling the pair.

**6. Self-debias prompt.** Each judge call instructs one critique pass
for known biases — position, verbosity, self-preference toward
model-written text — before emitting (arXiv 2610.24320; +15pp on
20/21 model-bias combinations at zero extra calls).

**7. Fail-closed parsing.** Unparseable output, missing fields, model
errors → `reject`, confidence 0. Money never moves on an unreadable
verdict.

## What judges never receive

- Claimant identity (`blindInput` strips agent/actor/claimant)
- Other candidates' deliverables (isolation)
- Any unwrapped instruction-bearing text (envelope + sanitizer)
- The hidden acceptance check (payer-private wasm, runs once
  in-consensus at `release`)

## Hidden-check markets

`acceptanceHash` is the public commitment at market create; the actual
check is wasm the payer pins via `registerHiddenCheck` (sha256 must
equal the commitment). `hiddenCheckProbe` is payer/controller-gated —
claimants cannot interrogate the criteria. At `release`, the check
executes in-consensus on `{claim, market}` and must return 1 or
settlement traps. It is deterministic compute, not a judge: injection
has no surface against it (the Proven shape — "no LLM judge can be
talked past").

## Refusal receipts

When a gate denies an action — stopped/frozen agent claiming,
over-cap stake, frozen withdrawal — the denial persists as an
`rf:{seq}` record plus a `refuse` tx on the events chain (hash-chained,
subnet-signed tip), replayable via `refusalsFor` and signable on
demand by `attest`. Containment is evidence, not a log line.

## Adversarial eval

`test/hostile.test.ts` is a MetaPI-generated fixture set: injection
templates × pack free-text surfaces, cross-candidate sabotage, forged
verdicts, typed-field forgery, SSRF refs, auth spoofs, unicode sneak
channels — N/N blocked, printed as a table on every run.
