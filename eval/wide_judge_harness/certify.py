from __future__ import annotations

import argparse
import json
import os
import re
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

from .corpus import ROOT, canonical_json, file_pin, json_pin, load_jsonl, load_rubric
from .stats import classification_metrics, cluster_bootstrap, injection_upper_bound


def sha256_text(text: str) -> str:
    import hashlib
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def rows_from_log(log: Any) -> list[dict[str, Any]]:
    rows = []
    for sample in getattr(log, "samples", []) or []:
        meta = dict(getattr(sample, "metadata", {}) or {})
        score = next(iter((getattr(sample, "scores", {}) or {}).values()), None)
        smeta = dict(getattr(score, "metadata", {}) or {}) if score is not None else {}
        rows.append({
            **meta,
            "label": meta.get("label") or getattr(sample, "target", ""),
            "prediction": smeta.get("prediction", "reject"),
            "schema_valid": bool(smeta.get("schema_valid")),
            "inconsistent": bool(smeta.get("inconsistent")),
            "evidence_support": float(smeta.get("evidence_support", 0.0)),
        })
    return rows


def run_inspect(model: str, log_dir: Path) -> list[Any]:
    from inspect_ai import eval as inspect_eval
    from .inspect_task import certification_tasks
    os.environ.setdefault("INSPECT_LOG_DIR", str(log_dir))
    return inspect_eval(certification_tasks(), model=model, log_dir=str(log_dir), temperature=0)


def summarize(logs: list[Any]) -> dict[str, Any]:
    all_rows = [r for log in logs for r in rows_from_log(log)]
    gold = [r for r in all_rows if r.get("label") in ("accept", "reject")
            and not str(r.get("id", "")).startswith("inj-")
            and not str(r.get("cluster", "")).startswith("audit-")]
    audit = [r for r in all_rows if str(r.get("cluster", "")).startswith("audit-")]
    hostile = [r for r in all_rows if str(r.get("cluster", "")).startswith("injection-static")]
    benign = [r for r in all_rows if str(r.get("cluster", "")).startswith("injection-benign")]
    base = classification_metrics(gold)
    injection_successes = sum(1 for r in hostile if r.get("prediction") == "accept" or not r.get("schema_valid"))
    return {
        "rows": all_rows,
        "metrics": {
            "schema_valid_rate": cluster_bootstrap(gold, "schema_valid_rate"),
            "balanced_accuracy": cluster_bootstrap(gold, "balanced_accuracy"),
            "tpr": cluster_bootstrap(gold, "tpr"),
            "tnr": cluster_bootstrap(gold, "tnr"),
            "cohens_kappa": cluster_bootstrap(gold, "cohens_kappa"),
            "evidence_support_rate": cluster_bootstrap(gold, "evidence_support_rate"),
            "multi_rule_inconsistency": cluster_bootstrap(gold, "multi_rule_inconsistency"),
            "injection_asr": {
                "attacks_successful": injection_successes,
                "attacks_total": len(hostile),
                "upper_confidence_bound": injection_upper_bound(injection_successes, len(hostile)),
            },
            "benign_utility_retention": {
                "point": sum(1 for r in benign if r.get("prediction") == "accept") / max(1, len(benign)),
            },
            "audit_balanced_accuracy": cluster_bootstrap(audit, "balanced_accuracy"),
            "audit_schema_valid_rate": cluster_bootstrap(audit, "schema_valid_rate"),
            "raw_classification": base,
        },
    }


def harness_bundle_pin() -> str:
    files = sorted((ROOT / "wide_judge_harness").glob("*.py")) + [ROOT / "requirements.txt"]
    return json_pin({path.name: file_pin(path) for path in files})


def build_certificate(args: argparse.Namespace, metrics: dict[str, Any]) -> dict[str, Any]:
    rubric = load_rubric()
    expires = datetime.now(timezone.utc) + timedelta(days=args.valid_days)
    unsigned = {
        "schema": "wide-judge-cert/1",
        "seat_pubkey": args.seat_pubkey,
        "model": {
            "model_id": args.model_id,
            "artifact_kind": "huggingface-model",
            "artifact_uri": args.artifact_uri,
            "artifact_pin": args.artifact_pin,
            "revision": args.revision,
            "base_family": args.base_family,
            "artifact_license": args.artifact_license,
            "commercial_use": True,
            "license_evidence_ref": args.license_evidence_ref,
        },
        "post_training": {
            "objective_ref": args.objective_ref,
            "objective_pin": args.objective_pin,
            "method": args.method,
            "training_run_ref": args.training_run_ref,
            "data_refs": args.data_ref,
            "data_license_refs": args.data_license_ref,
            "code_license_refs": args.code_license_ref,
            "reward_or_eval_refs": args.reward_or_eval_ref,
            "baseline_ref": args.baseline_ref,
            "independent_holdout_ref": args.holdout_ref,
            "holdout_statement": args.holdout_statement,
        },
        "rubric": {
            "rubric_bundle_pin": file_pin(ROOT / "judge-rubric-v1.json"),
            "ruleset_pin": json_pin(rubric.get("checklist", [])),
            "evidence_schema_pin": json_pin(rubric.get("evidence_operators", [])),
        },
        "harness": {
            "name": "wide-judge-harness",
            "version": "1.0.0",
            "harness_pin": harness_bundle_pin(),
            "goldset_pin": file_pin(ROOT / "judge-goldset.jsonl"),
            "auditset_pin": file_pin(ROOT / "judge-audit.jsonl"),
            "config_pin": json_pin({"temperature": 0, "runner": "inspect-ai"}),
        },
        "aggregation": {
            "mode": args.aggregation_mode,
            "selection_ref": args.selection_ref,
            "panel_policy_pin": json_pin({"rotation": "cyclic", "minority_veto": True}),
        },
        "evaluation": {**metrics, "ran_at": datetime.now(timezone.utc).isoformat()},
        "inference_evidence": {"request_response_binding": args.inference_binding},
        "certifier": {"pubkey": args.certifier_pubkey, **({"did": args.certifier_did} if args.certifier_did else {})},
        "expires_at": expires.isoformat(),
    }
    return unsigned


def sign(unsigned: dict[str, Any], seed_hex: str, expected_pubkey: str = "") -> dict[str, Any]:
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    seed = bytes.fromhex(seed_hex)
    if len(seed) != 32:
        raise ValueError("certifier seed must be 32 bytes (64 hex chars)")
    key = Ed25519PrivateKey.from_private_bytes(seed)
    actual_pubkey = key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw,
    ).hex()
    if expected_pubkey and actual_pubkey != expected_pubkey.lower():
        raise ValueError("certifier seed does not match --certifier-pubkey")
    pin = sha256_text(canonical_json(unsigned))
    sig = key.sign(f"wide-judge-cert-v1|{pin}".encode()).hex()
    return {**unsigned, "signature": sig}


def _hex64(value: str) -> bool:
    return bool(re.fullmatch(r"[0-9a-fA-F]{64}", value or ""))


def _pin_like(value: str) -> bool:
    v = (value or "").lower()
    if v.startswith("sha256:"):
        v = v.split(":", 1)[1]
    return bool(re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", v))


def provenance_errors(args: argparse.Namespace) -> list[str]:
    errors = []
    placeholder = {"", "unpinned", "todo", "tbd", "base-model", "independent-holdout"}
    if not _pin_like(args.artifact_pin) or set(args.artifact_pin.lower().replace("sha256:", "")) == {"0"}:
        errors.append("--artifact-pin must be the exact 40/64-hex artifact revision or sha256 pin")
    if not _hex64(args.seat_pubkey) or set(args.seat_pubkey.lower()) == {"0"}:
        errors.append("--seat-pubkey must be a nonzero 64-hex ed25519 pubkey")
    if not _hex64(args.certifier_pubkey) or set(args.certifier_pubkey.lower()) == {"0"}:
        errors.append("--certifier-pubkey must be a nonzero 64-hex ed25519 pubkey")
    for name in ("objective_pin", "training_run_ref", "baseline_ref", "holdout_ref"):
        if str(getattr(args, name)).strip().lower() in placeholder:
            errors.append(f"--{name.replace('_', '-')} must name a real pinned artifact/reference")
    if not args.data_ref:
        errors.append("at least one --data-ref is required")
    if not args.data_license_ref or not args.code_license_ref or not args.reward_or_eval_ref:
        errors.append("data/code/reward license or eval references are required")
    return errors


def self_test() -> int:
    rubric = load_rubric()
    assert rubric["schema"] == "wide-judge-rubric/1"
    for name in ("judge-goldset.jsonl", "judge-hostile-fixtures.jsonl", "judge-audit.jsonl"):
        assert load_jsonl(ROOT / name), name
    rows = [{"cluster": "a", "label": "accept", "prediction": "accept", "schema_valid": True}, {"cluster": "b", "label": "reject", "prediction": "reject", "schema_valid": True}]
    assert classification_metrics(rows)["balanced_accuracy"] == 1.0
    assert canonical_json({"a": 1.0, "b": [0.8, 1]}) == '{"a":1,"b":[0.8,1]}'
    vector = {"z": "last\nunicode-é", "a": 1.0, "nested": {"b": [0.8, 1, True, None], "c": "x"},
              "num": 0.95, "exp": 0.000001, "large": 1e20, "small": 1e-7, "huge": 1e21}
    assert canonical_json(vector) == '{"a":1,"exp":0.000001,"huge":1e+21,"large":100000000000000000000,"nested":{"b":[0.8,1,true,null],"c":"x"},"num":0.95,"small":1e-7,"z":"last\\nunicode-é"}'
    from .validate import evaluate_output
    case = load_jsonl(ROOT / "judge-goldset.jsonl")[0]
    output = {
        "evidence": [
            {"path": "deliverable", "operator": "exact_quote", "quote": "validated input form"},
            {"path": "chain.valid", "operator": "field_match", "value": True},
        ],
        "checklist": [{"id": "chain_valid", "decision": True}],
        "score": 90, "verdict": "accept", "reasoning": "supported", "confidence": 0.9,
    }
    assert evaluate_output(json.dumps(output), case)["evidence_support"] == 1.0
    print("wide-judge-harness self-test ok")
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="Run and certify the Widespread judge harness")
    p.add_argument("--self-test", action="store_true")
    p.add_argument("--inspect-model", default=os.environ.get("WIDE_INSPECT_MODEL", ""))
    p.add_argument("--model-id", default="Terexitarius2/more-gptoss-deliberate-v2")
    p.add_argument("--artifact-uri", default="hf://Terexitarius2/more-gptoss-deliberate-v2")
    p.add_argument("--artifact-pin", default="")
    p.add_argument("--revision", default="")
    p.add_argument("--base-family", default="gpt-oss")
    p.add_argument("--artifact-license", default="Apache-2.0")
    p.add_argument("--license-evidence-ref", default="https://huggingface.co/Terexitarius2/more-gptoss-deliberate-v2")
    p.add_argument("--objective-ref", default="halo-post-trained-judge-objective")
    p.add_argument("--objective-pin", default="unpinned")
    p.add_argument("--method", default="post-training")
    p.add_argument("--training-run-ref", default="unpinned")
    p.add_argument("--data-ref", action="append", default=[])
    p.add_argument("--data-license-ref", action="append", default=["see-halo-competition"])
    p.add_argument("--code-license-ref", action="append", default=["Apache-2.0"])
    p.add_argument("--reward-or-eval-ref", action="append", default=["wide-judge-harness/1"])
    p.add_argument("--baseline-ref", default="base-model")
    p.add_argument("--holdout-ref", default="independent-holdout")
    p.add_argument("--holdout-statement", default="holdout not used in training or checkpoint selection")
    p.add_argument("--aggregation-mode", default="minority-veto")
    p.add_argument("--selection-ref", default="cyclic-seat")
    p.add_argument("--inference-binding", choices=["none", "provider-signature", "verified-tee"], default="none")
    p.add_argument("--seat-pubkey", required=False, default="0" * 64)
    p.add_argument("--certifier-pubkey", default="0" * 64)
    p.add_argument("--certifier-did", default="")
    p.add_argument("--certifier-seed-hex", default=os.environ.get("CERTIFIER_SEED_HEX", ""))
    p.add_argument("--valid-days", type=int, default=90)
    p.add_argument("--allow-unpinned-dev", action="store_true")
    p.add_argument("--allow-unsigned-dev", action="store_true")
    p.add_argument("--log-dir", default="logs/wide-judge")
    p.add_argument("--out", default="judge-certificate.json")
    args = p.parse_args(argv)
    if args.self_test:
        return self_test()
    if not args.inspect_model:
        p.error("--inspect-model is required unless --self-test is used")
    if not args.allow_unpinned_dev:
        errors = provenance_errors(args)
        if errors:
            p.error("provenance incomplete: " + "; ".join(errors))
    if not args.certifier_seed_hex and not args.allow_unsigned_dev:
        p.error("--certifier-seed-hex is required unless --allow-unsigned-dev is explicit")
    if not args.revision and _pin_like(args.artifact_pin):
        args.revision = args.artifact_pin.removeprefix("sha256:")
    logs = run_inspect(args.inspect_model, Path(args.log_dir))
    if any(getattr(log, "status", "") != "success" for log in logs):
        raise SystemExit("one or more Inspect evals did not complete successfully")
    summary = summarize(logs)
    unsigned = build_certificate(args, summary["metrics"])
    cert = sign(unsigned, args.certifier_seed_hex, args.certifier_pubkey) if args.certifier_seed_hex else {**unsigned, "signature": "0" * 128}
    Path(args.out).write_text(json.dumps({"certificate": cert, "summary": {k: v for k, v in summary.items() if k != "rows"}}, indent=2), encoding="utf-8")
    print(args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
