# THREAT_MODEL.md — adjudication + money paths

Scope: the surfaces where an attacker-controlled string or request can
reach a judge, an auth gate, or a payout. Assets at risk: escrowed
bounties, emission mints, judge integrity, sealed deliverable secrecy.

## Trust boundaries

1. **Claimant → judge**: free text in `claim.payload`, commit messages,
   `diff_excerpt`, `sealed_deliverable`, `claim.ref`, `evidence.repo`.
2. **Funder → judge**: `bounty.spec`, `bounty.upstream`, hidden-check wasm.
3. **Network → worker**: HTTP routes; admin/ops verbs behind `isAuthorized`.
4. **Claimant → fetch**: URLs packs and evidence-gathering dereference.
5. **Judge → settlement**: verdict JSON → confidence gate → oracle-signed
   `wide-verdict` → `release`.

## Threats and controls

| # | Threat | Vector | Control | Residual |
|---|---|---|---|---|
| T1 | Prompt injection steers verdict | instruction text in claim fields | envelope + deterministic sanitizer + "data not instructions" system rule | novel phrasings the ruleset misses — mitigated by the optional sentry scanner (learned span-localization belt, JUDGE_SENTRY_*) + T3 isolation + T6 veto |
| T2 | Cross-candidate sabotage / sealed-secret exfiltration | all candidates in one prompt (fixed) | per-candidate isolation: one deliverable per call, off-model aggregation | — |
| T3 | Confidence inflation | self-reported `confidence` field | logprob mass on the verdict token (`confidence_source: "logprobs"`) | APIs without logprobs fall back to self-report (flagged) |
| T4 | Layout/verbosity bias | position, length, formatting | paired surface-intervention scoring: `mean − |Δ|` heuristic attenuation; `vd` rolling on `jcal:` | interventions cover field-order only today; no causal/debiasing proof |
| T5 | Forged verdict in deliverable | JSON blob mimicking output schema | envelope marks it data; emit-directives stripped; fail-closed parse accepts model output only | — |
| T6 | Judge approves slop | single-model acceptance | minority-veto panel; `MIN_CONFIDENCE` gate; disputes/courts with slashing | correlated family errors — roster rotates families |
| T7 | SSRF via claim/ref/repo URLs | `http://169.254.169.254`, RFC1918, odd ports, redirect hops | `checkPublicUrl` + `guardedFetch` on pack `ctx.fetch`, evidence, identity, feed, hats surfaces | DNS-rebinding to private ranges (Workers can't pre-resolve) — documented |
| T8 | Implicit-open admin | unset `ADMIN_TOKEN` previously opened ops routes | fail-closed `isAuthorized`; `DEV_OPEN=1` explicit dev escape only | — |
| T9 | Injection → payout via verdict spoof | `bot-verdict`/`mirrors` endpoints | bearer auth + defense-in-depth gates inside handlers | token theft is out of scope |
| T10 | Claimant reverse-engineers hidden check | probing the acceptance wasm | `hiddenCheckProbe` payer/controller-gated; check runs once at settle | payer could leak own check — consensual |
| T11 | Leashed-agent capture | stolen agent key spends | `ag:{p}` modes/caps gate claims + withdrawals; refusals produce replayable receipts | controller capture is governance's problem |
| T12 | Model substitution / fake judge | operator swaps model or output | certified-seat artifact/harness pins plus `provider_tee` signatures over exact request/response bytes and, for `verified-tee` certificates, compose-manager evidence that the attested deployment serves the pinned Hugging Face snapshot; unsigned endpoints are explicitly `request_response_binding:none` | Workers-AI and the live Modal fallback paths are unsigned; a certificate without provider/TEE binding is measurement evidence, not proof of remote weight identity |

## Assumptions

- NEAR AI `provider_tee` signatures verify the exact bytes — a verified
  response really ran in the model's TEE. Weight identity additionally
  depends on the measured compose-manager deployment, image provenance,
  and Hugging Face revision evidence described in `docs/judge-certification-v1.md`.
- The canister's wasm evaluator is deterministic: same input, same
  verdict, every replica — that's why hidden checks gate settlement.
- The events chain's hash chain + subnet-signed tip is the integrity
  anchor for refusal receipts and settlement evidence.

## Out of scope

- Malicious funder behavior toward claimants beyond on-market terms.
- Social engineering of human operators.
- Attacks requiring compromise of the model provider or ICP subnet.
