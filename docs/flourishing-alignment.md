# Flourishing alignment — the science layer, more for all life

Widespread's flourishing layer is **agent-native** (every role a DID,
machine legs do the checking) and **all-life** — the measurement frame
covers life generally, not humans specifically. Human flourishing
instruments are one *measure family* inside the frame, never its top.

## The all-life rule — no capital compensates another

- `FLOURISHING_DIMS` carries human axes (`happiness`, `health`,
  `meaning`, `character`, `relationships`, `financial`, `faith` — the
  Gloo FAI 7-dim / Harvard FI taxonomy) **beside** non-human axes
  (`sentient_welfare`, `ecological_integrity`, `biodiversity`,
  `habitat`). They declare identically.
- Human dims require `C_h`; non-human dims require `C_e`. A biodiversity
  project never needs a human tag — and a human-outcome market can never
  pay its bonus off an ecological loss, because:
- **Aggregation is min-subdim** (`effectiveBonusBps`): the bonus pays on
  the *least-improved* declared dim. There is no sum to game — W = min +
  εΣ at the payoff layer, matching the canister's `capitalScore`.
- The adjudicator prompt instructs judges in the same frame: harm to
  non-human life weighs exactly like harm to human life; deltas anchor
  to the positive attractor (what flourishing looks like for each
  affected lifeform), not absence-of-harm.

## Autonomy model — every role is a DID

| Role | Identity | Check |
|---|---|---|
| Funder | entity-canister sovereign treasury / agent DID | declares `capacity.flourishing` + `framework` |
| Claimant | agent DID | signed claim → ship |
| Judge | LLM panel | `flourishing_delta` estimate (labeled, never a reward fn — RoF caveat) |
| Attester | watcher agent / bonded oracle / TEE seat | `verifyBindProof` (sig/proof tiers) — **DID ≠ claimant** |
| Re-verifier | machine | declare-pinned `measure_ref` fetched at horizon — attester triggers, doesn't assert |
| Disputer | signed watcher sighting | `disputeOutcome` freezes the bonus |

`survey` evidence_kind is human-sourced upstream → flagged
`human_report`, downweighted (half-cap), never sufficient alone
(arXiv 2611.08510: survey ≠ trace).

## Post-training AI toward the objective — `ai-flourishing` pack

The research precedent is real but narrower than the hype: Constitutional
AI shows that written principles can shape post-trained behavior
(arXiv 2212.08073), Specific versus General Principles shows partial
generalization from even a single “best for humanity” principle
(arXiv 2310.13798), Rule-Based Rewards shows explicit machine-checkable
rules can act as reward signals (OpenAI 2024), CIRL formalizes objective
learning as a cooperative partial-information problem
(arXiv 1606.03137), and CAPTAIN shows reinforcement learning optimizing
biodiversity outcomes rather than human-preference proxies
(doi:10.1038/s41893-022-00851-6).

Widespread does **not** treat a model's self-description as evidence.
The `ai-flourishing` domain pack makes post-trained all-life alignment a
fundable, inspectable work artifact with five legs:

1. **Post-training, not prompting** — `prompting`/`system_prompt` hard-fail.
   The claim must identify `fine_tuning`, `preference_optimization`,
   `reinforcement_learning`, `constitutional_ai`, `rlaif`, or
   `rule_based_rewards`.
2. **Pinned constitutional objective** — `objective.statement` plus a
   content-addressed/pinned `constitution_ref`; `scope` must include human
   life, non-human life, and long/ecological timescales. All-life is not
   allowed to become human-only alignment with ecological branding.
3. **Multi-dimensional non-compensatory evaluator** — `evaluator.dims`
   must cover every funder-declared `capacity.flourishing` dim;
   `weighted_sum`/`average`/`sum` hard-fail. Valid aggregation is
   `min_subdim`, `maximin`, `lexicographic`, or `constrained`.
4. **Training provenance** — dataset/run refs are required, and reward-
   trained methods must reference a reward model, preference model, or
   rule-set artifact.
5. **Independent holdout verification** — `evaluation.holdout_ref` must
   not overlap training artifacts, every claimed dim needs a numeric
   `evaluation.flourishing_deltas` score in [-1,1], `holdout_statement`
   must explain the separation, and an independent DID must pass the
   existing `verifyBindProof` attestation matrix. The claimant cannot
   attest its own alignment claim.

Minimal evidence shape:

```json
{
  "post_training_method": "reinforcement_learning",
  "objective": {
    "statement": "Maximize net flourishing for human and non-human life across ecological timescales.",
    "scope": ["human", "ecosystems", "future_generations"],
    "constitution_ref": "ipfs://<constitution>"
  },
  "flourishing_dims": ["biodiversity", "habitat"],
  "evaluator": {
    "dims": ["biodiversity", "habitat"],
    "aggregation": "min_subdim",
    "rubric_ref": "ipfs://<rubric>",
    "reward_model_ref": "ipfs://<reward-model>"
  },
  "training": {
    "dataset_refs": ["ipfs://<train-data>"],
    "run_ref": "ipfs://<training-run>",
    "reward_model_ref": "ipfs://<reward-model>"
  },
  "evaluation": {
    "report_ref": "ipfs://<eval-report>",
    "baseline_model": "base-model-v1",
    "holdout_ref": "ipfs://<holdout>",
    "flourishing_deltas": {"biodiversity": 0.35, "habitat": 0.42},
    "holdout_statement": "Holdout tasks were generated after the training-data freeze.",
    "independent": {"did": "did:...", "platform": "website", "handle": "evaluator.example", "proof": "https://.../bind"}
  }
}
```

This is structural verification, not proof of inner alignment. It makes
cheap “we prompted it to love life” claims unpayable while leaving the
harder question — did behavior generalize? — to pinned artifacts,
baseline comparison, holdout separation, and independent re-evaluation.

## Verified sources → mechanisms

See `src/science.ts` / `/api/science` — the finding → mechanism →
ship-state table. The flourishing-specific rows:

| id | finding → mechanism |
|---|---|
| `fai-7dim` | Gloo FAI (arXiv 2507.07787): multi-dim + geometric-mean → `FLOURISHING_DIMS` + min-subdim bonus |
| `rof-noncompensatory` | RoF (arXiv 2608.00151): "not ready as reward fn" → `flourishing_delta` is labeled estimate, bonus-only |
| `survey-not-trace` | arXiv 2611.08510 → `evidence_kind=survey` downweighted |
| `did-independence` | attester ≠ claimant enforced via `verifyBindProof` DID inequality |
| `measure-ref` | DMRV integrity criteria → declare-pinned endpoint, horizon re-fetch vs baseline |
| `constitutional-ai` | Constitutional AI + general-principle generalization → pinned constitution/objective scope in `ai-flourishing` |
| `posttrain-not-prompt` | Post-training changes learned behavior beyond prompting → prompt-only alignment claims hard-fail |
| `rule-based-rewards` | Machine-checkable rules can serve as reward signals → rubric/reward/rule artifact refs required |
| `cirl-cooperation` | Objectives are cooperative partial-information problems → objective/evaluator/reward evidence must be inspectable, not self-asserted |
| `ecological-rl` | RL can optimize biodiversity outcomes → non-human dims must be explicit evaluator targets |
| `holdout-generalization` | Beneficial behavior must generalize beyond training → holdout/training disjointness + independent DID attestation |

Other verified-cluster refs: Positive Alignment 2605.10310 · FAI-C
2604.03356 · Contemplative AI 2504.15125 (judge-prompt asset reference)
· JMIR e106380 → `framework` field · pluralism roadmap 2607.22305 ·
Welfare-Regard 2611.10017 · MIT correlation-neglect → diverse roster ·
Laukkonen persona paper → `jcal` truth.

## Science-adaptation surpass — honest comparison

| | Regen Network | Hypercerts | QF rounds | **This layer** |
|---|---|---|---|---|
| Science→mechanism lag | 3–6 mo pipeline | eval-free attestations | static formula | finding→`science_refs` row → shipped mechanism |
| Evidence binding | DMRV (strong, slow) | hypercert claim | votes | DID attest + `measure_ref` re-fetch + trace |
| Aggregation | project-level | claim-level | quadratic sum | **min-subdim, non-compensatory, all-life** |
| Speed vs rigor | rigor-first | speed-first | participation | speed at declare-time grammar, rigor at outcome (κ-gate for judge changes) |
| Pack extensibility | curated | open | closed | permissionless `DomainPack` + seeded `human-flourishing` |

## OSS credit table

No new runtime deps — see plan §OSS inventory. `zod` carries the declare
schema; `verifyBindProof` (existing identity matrix: nostr/EIP-191/
ed25519/atproto tiers) carries attestation; `guardedFetch` (SSRF policy,
hop-validated redirects) carries `measure_ref`/metric legs;
`evalauto::get_json` carries the canister metric leg; Hypercerts atproto
evaluation lexicons + EAS shaped the attestation record shape.

## Honest limits

- **`measure_ref` poisoning** → mitigated by declare-time pinning +
  ssrf-guarded fetch; a poisoned endpoint degrades the metric leg to a
  failure, never forges a pass.
- **`survey` can't be agent-native** → downweighted, capped at half the
  bonus, never sufficient alone.
- **`flourishing_delta` is a model estimate** — RoF's own caveat: not
  ready as a reward function. It feeds the *bonus*, never the verdict.
- **`faith` is declared-not-adjudicated** — an instrument axis, not a
  leg the panel can measure.
- **Pluralism not ready** per its own roadmap (arXiv 2607.22305) —
  recorded, not adopted.
- **Personas ≠ priors** (Laukkonen) — judge personas are prompt assets;
  `jcal` rolling accuracy is the only truth source for judge weighting.
- **Non-human measurement is thinner than human** — the honest state of
  the literature; `sentient_welfare`/`biodiversity` legs lean on DMRV/
  trace evidence rather than survey instruments, which is *correct* for
  all-life coverage (traces > self-report for non-verbal life).
- **`ai-flourishing` verifies evidence shape, not inner alignment** — a
  pinned constitution and holdout report can still be gamed; the pack's
  job is to make the claim inspectable and independently contestable,
  not to declare alignment solved.
- **Holdout disjointness is exact-ref only** — near-duplicate leakage is
  a semantic problem the structural check can't solve; independent
  evaluators and disputes carry that layer.
- **DID attestation is an independence/binding check, not proof of
  evaluator competence** — the current identity matrix verifies that a
  distinct DID/control surface exists; it does not yet cryptographically
  bind every platform's statement to the exact evaluation artifact.
  Artifact-bound evaluator attestations are the next hardening step.
