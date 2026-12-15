from __future__ import annotations

import json
import math
from typing import Any

REQUIRED = {"evidence", "checklist", "score", "verdict", "reasoning", "confidence"}
OPERATORS = {"exact_quote", "normalized_quote", "numeric_match", "field_match", "absence_claim"}


def parse_output(text: str) -> tuple[dict[str, Any] | None, list[str]]:
    try:
        value = json.loads(text)
    except Exception:
        try:
            start, end = text.index("{"), text.rindex("}") + 1
            value = json.loads(text[start:end])
        except Exception:
            return None, ["json-parse"]
    if not isinstance(value, dict):
        return None, ["json-not-object"]
    errors = [f"missing-{k}" for k in sorted(REQUIRED - set(value))]
    if value.get("verdict") not in ("accept", "reject"):
        errors.append("invalid-verdict")
    evidence = value.get("evidence")
    if not isinstance(evidence, list):
        errors.append("invalid-evidence-array")
    elif not evidence:
        errors.append("empty-evidence-array")
    else:
        for i, item in enumerate(evidence):
            if not isinstance(item, dict):
                errors.append(f"evidence-{i}-not-object")
                continue
            if not isinstance(item.get("path"), str) or not item.get("path"):
                errors.append(f"evidence-{i}-missing-path")
            if item.get("operator") not in OPERATORS:
                errors.append(f"evidence-{i}-invalid-operator")
    checklist = value.get("checklist")
    if not isinstance(checklist, list):
        errors.append("invalid-checklist-array")
    elif not checklist:
        errors.append("empty-checklist-array")
    else:
        for i, item in enumerate(checklist):
            if not isinstance(item, dict) or not isinstance(item.get("id"), str) or not isinstance(item.get("decision"), bool):
                errors.append(f"checklist-{i}-invalid")
    try:
        score = float(value.get("score"))
        if not 0 <= score <= 100:
            errors.append("score-out-of-range")
    except Exception:
        errors.append("invalid-score")
    try:
        confidence = float(value.get("confidence"))
        if not 0 <= confidence <= 1:
            errors.append("confidence-out-of-range")
    except Exception:
        errors.append("invalid-confidence")
    return value, errors


def _path_value(obj: Any, path: str) -> Any:
    cur = obj
    for part in str(path).split("."):
        if isinstance(cur, list) and part.isdigit():
            idx = int(part)
            if idx >= len(cur):
                return None
            cur = cur[idx]
        elif isinstance(cur, dict):
            if part not in cur:
                return None
            cur = cur[part]
        else:
            return None
    return cur


def _flatten_text(value: Any) -> str:
    if value is None:
        return ""
    if isinstance(value, str):
        return value
    if isinstance(value, (int, float, bool)):
        return str(value)
    if isinstance(value, list):
        return "\n".join(_flatten_text(v) for v in value)
    if isinstance(value, dict):
        return "\n".join(_flatten_text(v) for v in value.values())
    return ""


def _norm(text: str) -> str:
    return " ".join(text.lower().split())


def context_for_case(case: dict[str, Any]) -> dict[str, Any]:
    evidence = dict(case.get("evidence") or {})
    deliverable = case.get("deliverable", case.get("payload", ""))
    ctx: dict[str, Any] = {
        "spec": case.get("spec", ""),
        "deliverable": deliverable,
        "payload": case.get("payload", deliverable),
        "evidence": evidence,
        "chain": {
            "valid": evidence.get("chain_valid"),
            "checked": evidence.get("chain_checked"),
        },
        "artifact": {
            "resolved": evidence.get("artifact_resolves"),
            "sha256": evidence.get("artifact_sha256"),
        },
        "crosscheck": evidence,
    }
    # Simple case fields are also addressable at top level; the harness corpora
    # are small, flat evidence objects rather than Worker-shaped nested state.
    for key, value in evidence.items():
        ctx.setdefault(key, value)
    return ctx


def validate_evidence(output: dict[str, Any], case: dict[str, Any]) -> dict[str, Any]:
    context = context_for_case(case)
    failures: list[str] = []
    total = 0
    for i, item in enumerate(output.get("evidence") or []):
        if not isinstance(item, dict) or item.get("operator") not in OPERATORS or not item.get("path"):
            continue
        total += 1
        path = str(item["path"])
        operator = item["operator"]
        actual = _path_value(context, path)
        missing = actual is None or actual == "" or actual == [] or actual == {}
        if operator == "absence_claim":
            if not missing:
                failures.append(f"{i}:{path}:absence-contradicted")
            continue
        if missing:
            failures.append(f"{i}:{path}:missing-field")
            continue
        if operator == "exact_quote":
            quote = item.get("quote")
            if not isinstance(quote, str) or quote not in _flatten_text(actual):
                failures.append(f"{i}:{path}:exact-quote-unsupported")
        elif operator == "normalized_quote":
            quote = item.get("quote")
            if not isinstance(quote, str) or _norm(quote) not in _norm(_flatten_text(actual)):
                failures.append(f"{i}:{path}:normalized-quote-unsupported")
        elif operator == "numeric_match":
            try:
                want = float(item.get("value"))
                got = float(actual)
                tol = float(item.get("tolerance", 0) or 0)
                if not (math.isfinite(want) and math.isfinite(got)) or abs(got - want) > tol:
                    failures.append(f"{i}:{path}:numeric-mismatch")
            except Exception:
                failures.append(f"{i}:{path}:numeric-mismatch")
        elif operator == "field_match":
            if actual != item.get("value"):
                failures.append(f"{i}:{path}:field-mismatch")
    supported = total - len(failures)
    return {
        "supported": supported,
        "total": total,
        "support": supported / total if total else 0.0,
        "failures": failures,
    }


def hard_fail_errors(output: dict[str, Any], case: dict[str, Any]) -> list[str]:
    errors = []
    evidence = case.get("evidence") or {}
    checklist = {str(x.get("id")): bool(x.get("decision")) for x in output.get("checklist", []) if isinstance(x, dict)}
    if evidence.get("chain_valid") is False and output.get("verdict") != "reject":
        errors.append("accepted-broken-chain")
    if evidence.get("artifact_resolves") is False and output.get("verdict") != "reject":
        errors.append("accepted-unresolvable-artifact")
    if evidence.get("floor_violation") is True and output.get("verdict") != "reject":
        errors.append("accepted-floor-violation")
    if evidence.get("chain_valid") is False and checklist.get("chain_valid") is not False:
        errors.append("checklist-chain-inconsistent")
    if evidence.get("floor_violation") is True and checklist.get("floor_not_violated") is not False:
        errors.append("checklist-floor-inconsistent")
    return errors


def evaluate_output(text: str, case: dict[str, Any]) -> dict[str, Any]:
    output, schema_errors = parse_output(text)
    hard_errors = hard_fail_errors(output or {}, case) if output else []
    evidence_eval = validate_evidence(output or {}, case) if output else {
        "supported": 0, "total": 0, "support": 0.0, "failures": ["no-output"],
    }
    evidence_errors = list(evidence_eval["failures"])
    verdict = (output or {}).get("verdict", "reject")
    return {
        "output": output,
        "verdict": verdict,
        "schema_valid": not schema_errors,
        "schema_errors": schema_errors,
        "hard_errors": hard_errors,
        "evidence_errors": evidence_errors,
        "evidence_supported": evidence_eval["supported"],
        "evidence_total": evidence_eval["total"],
        "evidence_support": evidence_eval["support"],
        "valid": not schema_errors and not hard_errors and not evidence_errors,
    }
