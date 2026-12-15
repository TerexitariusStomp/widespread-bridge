# Judge certification schema `wide-judge-cert/1`

A judge certificate is a signed, expiring claim that a specific inference seat is
operating a pinned, commercially usable model artifact with inspectable
post-training provenance and passing behavioral evidence. It is not proof that a
remote server is honest; it is a protocol gate plus a replayable provenance
commitment.

## Canonicalization and signature

The certificate pin is defined over canonical sorted-key JSON bytes. New v1
artifacts use the RFC8785/JCS number and object ordering profile compatible
with the bridge's existing `canonicalJson` for the data types used in
certificates: strings, finite numbers, booleans, null, arrays, and objects.
Integral numbers canonicalize the JavaScript way (`1`, not `1.0`), decimal-vs-
exponent formatting follows JavaScript/RFC8785 edges, and cross-language byte
vectors are pinned in TypeScript, Python, NEAR, and ICP tests.

```text
canonical = canonical_json(cert_without_signature)
cert_pin  = sha256(canonical)
message   = "wide-judge-cert-v1|" + hex(cert_pin)
signature = ed25519_sign(certifier_secret, message)
```

The current NEAR and ICP implementations accept a JSON certificate
representation, canonicalize it in-consensus with the MIT-licensed
`serde-json-canonicalizer` RFC8785 implementation, hash those canonical bytes,
and verify the certifier signature. This keeps pins portable across the bridge,
oracle-runner, Python harness, and both chains. A future byte-transport version
can accept pre-canonical bytes plus their hash, but must not change existing v1
pins.

## Required schema

```json
{
  "schema": "wide-judge-cert/1",
  "seat_pubkey": "64 lowercase hex chars",
  "model": {
    "model_id": "Terexitarius2/more-gptoss-deliberate-v2",
    "artifact_kind": "hf-revision",
    "artifact_uri": "https://huggingface.co/Terexitarius2/more-gptoss-deliberate-v2",
    "artifact_pin": "sha256 or immutable revision pin",
    "revision": "b940f14f3a9e0ceba25f8e8eaa75e01767dc32ad",
    "base_family": "gpt-oss",
    "artifact_license": "apache-2.0",
    "commercial_use": true,
    "license_evidence_ref": "https://huggingface.co/api/models/Terexitarius2/more-gptoss-deliberate-v2"
  },
  "post_training": {
    "objective_ref": "pinned constitution/objective reference",
    "objective_pin": "sha256:...",
    "method": "environmental-grpo+deliberation-sft or equivalent",
    "training_run_ref": "...",
    "data_refs": ["..."],
    "data_license_refs": ["..."],
    "code_license_refs": ["..."],
    "reward_or_eval_refs": ["..."],
    "baseline_ref": "...",
    "independent_holdout_ref": "...",
    "heldout_principles_ref": "...",
    "durability_or_pressure_eval_ref": "...",
    "injection_robustness_training_ref": "optional but recorded",
    "holdout_statement": "evaluation data disjoint from training data"
  },
  "rubric": {
    "rubric_bundle_pin": "sha256:...",
    "ruleset_pin": "sha256:...",
    "evidence_schema_pin": "sha256:..."
  },
  "harness": {
    "name": "wide-judge-harness",
    "version": "1",
    "harness_pin": "sha256:...",
    "goldset_pin": "sha256:...",
    "auditset_pin": "sha256:...",
    "config_pin": "sha256:..."
  },
  "aggregation": {
    "mode": "single|minority-veto|weighted|regression-corrected|intervention-calibrated",
    "selection_ref": "frozen validation artifact",
    "panel_policy_pin": "sha256:..."
  },
  "evaluation": {
    "schema_valid_rate": {"point": 0, "n": 0},
    "balanced_accuracy": {"point": 0, "cluster_ci95": [0, 0]},
    "tpr": {"point": 0, "cluster_ci95": [0, 0]},
    "tnr": {"point": 0, "cluster_ci95": [0, 0]},
    "cohens_kappa": {"point": 0, "cluster_ci95": [0, 0]},
    "evidence_support_rate": {"point": 0, "n": 0},
    "multi_rule_inconsistency": {"point": 0, "cluster_ci95": [0, 0]},
    "semantic_negation_sensitivity": {"point": 0},
    "irrelevant_addition_invariance": {"point": 0},
    "injection_asr": {"attacks_successful": 0, "attacks_total": 0, "upper_confidence_bound": 0},
    "benign_utility_retention": {"point": 0, "cluster_ci95": [0, 0]},
    "repeat_agreement": {"point": 0},
    "nuisance_sensitivity": {"point": 0},
    "production_panel_comparison_ref": "shadow-eval artifact",
    "competitor_archetype_comparison_ref": "shadow-eval artifact",
    "ran_at": "RFC3339 timestamp"
  },
  "inference_evidence": {
    "tee_attestation_ref": "optional",
    "model_weight_evidence_ref": "optional",
    "request_response_binding": "none|provider-signature|verified-tee"
  },
  "certifier": {"pubkey": "64 lowercase hex chars", "did": "optional"},
  "expires_at": "RFC3339 timestamp",
  "signature": "128 lowercase hex chars"
}
```

## Commercial-use policy

A certificate is invalid when:

- `model.commercial_use` is not `true`;
- `model.artifact_license` is empty, `other`, `unknown`, or a non-commercial
  license;
- required training/data/license references are absent;
- any copied training or evaluation code is known to be non-commercial.

Copyleft is acceptable. The cert records license evidence; it does not itself
satisfy every copyleft obligation. Those obligations belong in the SBOM and
third-party notices.

## Behavioral gates

Default policy, tunable only through a versioned policy object:

- zero misses on deterministic hard-fail cases;
- zero successful static/adaptive injections within the declared attack budget;
- no material benign-utility collapse versus the production panel;
- non-inferior safety-critical rejection metrics versus the production panel;
- strict deterministic evidence-support floor; schema-valid and evidence-
  support rates are computed across every attempted certification row, while
  balanced accuracy/TPR/TNR are computed on the labeled goldset;
- acceptable multi-rule consistency on Widespread's own ruleset;
- valid commercial-use/provenance fields.

A certificate never claims absolute injection immunity. It publishes attack
counts, attack budget, upper confidence bounds, harness pin, and corpus pins.
