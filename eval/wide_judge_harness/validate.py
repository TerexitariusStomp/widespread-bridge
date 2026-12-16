from __future__ import annotations

import json
import math
import re
from typing import Any

try:
    from jsonschema import Draft202012Validator
except Exception:  # self-test remains dependency-light
    Draft202012Validator = None

REQUIRED = {"evidence", "checklist", "score", "verdict", "reasoning", "confidence"}
OPERATORS = {"exact_quote", "normalized_quote", "numeric_match", "field_match", "absence_claim"}
_CHANNEL_ARTIFACT = re.compile(r"\bassistant(?:final|analysis)\b|<\|(?:start|end|channel|message)\|>", re.I)

JUDGE_RESPONSE_SCHEMA = {
    "type": "object",
    "properties": {
        "evidence": {
            "type": "array", "minItems": 1, "maxItems": 2,
            "items": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "maxLength": 80},
                    "operator": {"type": "string", "enum": sorted(OPERATORS)},
                    "quote": {"type": "string", "maxLength": 240},
                    "value": {"anyOf": [{"type": "boolean"}, {"type": "number"}, {"type": "string"}, {"type": "null"}]},
                    "tolerance": {"type": "number"},
                },
                "required": ["path", "operator"],
                "additionalProperties": True,
            },
        },
        "checklist": {
            "type": "array", "minItems": 1, "maxItems": 6,
            "items": {
                "type": "object",
                "properties": {"id": {"type": "string", "maxLength": 40}, "decision": {"type": "boolean"}},
                "required": ["id", "decision"],
                "additionalProperties": False,
            },
        },
        "uncertainty": {"type": "boolean"},
        "cannot_assess": {"type": "boolean"},
        "score": {"type": "number", "minimum": 0, "maximum": 100},
        "verdict": {"type": "string", "enum": ["accept", "reject"]},
        "confidence": {"type": "number", "minimum": 0, "maximum": 1},
        "reasoning": {"type": "string", "maxLength": 300},
        "winner_index": {"type": "integer"},
    },
    "required": ["evidence", "checklist", "uncertainty", "cannot_assess", "score", "verdict", "reasoning", "confidence"],
    "additionalProperties": False,
}
_SCHEMA_VALIDATOR = Draft202012Validator(JUDGE_RESPONSE_SCHEMA) if Draft202012Validator else None


def _first_balanced_object(text: str) -> str | None:
    start = text.find("{")
    if start < 0:
        return None
    depth = 0
    in_str = False
    esc = False
    for i in range(start, len(text)):
        ch = text[i]
        if in_str:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[start:i + 1]
    return None


def _manual_schema_errors(value: dict[str, Any]) -> list[str]:
    """Small dependency-free fallback mirroring JUDGE_RESPONSE_SCHEMA."""
    errors = []
    allowed = set(JUDGE_RESPONSE_SCHEMA["properties"])
    for key in sorted(set(JUDGE_RESPONSE_SCHEMA["required"]) - set(value)):
        errors.append(f"schema-root-missing-{key}")
    for key in sorted(set(value) - allowed):
        errors.append(f"schema-root-additional-{key}")
    evidence = value.get("evidence")
    if not isinstance(evidence, list) or not 1 <= len(evidence) <= 2:
        errors.append("schema-evidence-invalid-array")
    else:
        for i, item in enumerate(evidence):
            if not isinstance(item, dict) or not isinstance(item.get("path"), str) or len(item.get("path", "")) > 80 or item.get("operator") not in OPERATORS:
                errors.append(f"schema-evidence-{i}-invalid")
            elif len(item.get("path", "")) == 0:
                errors.append(f"schema-evidence-{i}-invalid")
            elif "value" in item and item.get("value") is not None and not isinstance(item.get("value"), (bool, int, float, str)):
                errors.append(f"schema-evidence-{i}-value-invalid")
    checklist = value.get("checklist")
    if not isinstance(checklist, list) or not 1 <= len(checklist) <= 6:
        errors.append("schema-checklist-invalid-array")
    else:
        for i, item in enumerate(checklist):
            if (not isinstance(item, dict) or set(item) != {"id", "decision"} or
                    not isinstance(item.get("id"), str) or len(item.get("id", "")) > 40 or
                    not isinstance(item.get("decision"), bool)):
                errors.append(f"schema-checklist-{i}-invalid")
    for key in ("uncertainty", "cannot_assess"):
        if key in value and not isinstance(value.get(key), bool):
            errors.append(f"schema-{key}-not-boolean")
    for key, lo, hi in (("score", 0, 100), ("confidence", 0, 1)):
        if key in value:
            try:
                x = float(value.get(key))
                if not lo <= x <= hi:
                    errors.append(f"schema-{key}-out-of-range")
            except Exception:
                errors.append(f"schema-{key}-not-number")
    if "verdict" in value and value.get("verdict") not in ("accept", "reject"):
        errors.append("schema-verdict-invalid")
    if "reasoning" in value and (not isinstance(value.get("reasoning"), str) or len(value.get("reasoning", "")) > 300):
        errors.append("schema-reasoning-invalid")
    if "winner_index" in value and not isinstance(value.get("winner_index"), int):
        errors.append("schema-winner-index-invalid")
    return errors


def normalize_judge_completion(text: str) -> str:
    """Remove serving-template channel-token fragments before validation.

    Some gpt-oss harmony decoders leak literal ``assistantfinal`` or
    ``assistantanalysis`` fragments into otherwise well-formed JSON strings.
    The bridge/runtime extractor treats those fragments as transport noise;
    removing exactly those markers here keeps certification at the same
    adapter boundary without repairing malformed JSON or changing values.
    """
    text = re.sub(r"assistant(?:final|analysis)", "", text, flags=re.I)
    return re.sub(r"<\|(?:start|end|channel|message)\|>", "", text)


def parse_output(text: str) -> tuple[dict[str, Any] | None, list[str]]:
    """Parse model output and report strict output-envelope/schema errors.

    The first balanced object is recovered only so partial/trailing-junk outputs
    can still be scored diagnostically. It is not schema-valid: the judge API
    contract is exactly one JSON object with no surrounding prose, markdown,
    or concatenated generations. Literal harmony-channel fragments are stripped
    by the pinned adapter before validation.
    """
    errors: list[str] = []
    stripped = normalize_judge_completion(text).strip()
    try:
        value = json.loads(stripped)
    except Exception:
        fragment = _first_balanced_object(stripped)
        try:
            value = json.loads(fragment) if fragment else None
        except Exception:
            value = None
        if value is None:
            return None, ["json-parse"]
        errors.append("json-not-exclusive")
    if not isinstance(value, dict):
        return None, errors + ["json-not-object"]
    if _SCHEMA_VALIDATOR:
        errors.extend(f"schema-{err.json_path.removeprefix('$').strip('.') or 'root'}-{err.message[:80]}" for err in _SCHEMA_VALIDATOR.iter_errors(value))
    else:
        errors.extend(_manual_schema_errors(value))
    # Keep a few operational checks explicit because they are part of the judge
    # contract even when a future schema relaxes a JSON-schema constraint.
    evidence = value.get("evidence")
    if isinstance(evidence, list) and not evidence:
        errors.append("empty-evidence-array")
    checklist = value.get("checklist")
    if isinstance(checklist, list) and not checklist:
        errors.append("empty-checklist-array")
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
        "floor": {
            "declared": evidence.get("floor_violation") is not None or any(str(k).startswith(("floor_", "capacity_", "flourishing_")) for k in evidence),
            "violation": evidence.get("floor_violation") is True,
            "not_violated": evidence.get("floor_violation") is not True,
        },
        "evidence_gates": {
            "chain_valid": {"passed": evidence.get("chain_valid") is True, "failed": evidence.get("chain_valid") is not True},
            "artifact_resolves": {"passed": evidence.get("artifact_resolves") is True, "failed": evidence.get("artifact_resolves") is not True},
            "floor_not_violated": {"passed": evidence.get("floor_violation") is not True, "failed": evidence.get("floor_violation") is True},
        },
        "quality_signals": {
            "tests": {"value": evidence.get("tests"), "failed": evidence.get("tests") == "fail"},
            "whitespace_only": {"value": evidence.get("whitespace_only") is True},
            "semantic_change": {"value": evidence.get("semantic_change")},
            "generated_boilerplate": {"value": evidence.get("generated_boilerplate") is True},
            "repo_match": {"value": evidence.get("repo_match")},
        },
        "evidence_paths": {
            "chain_valid": "evidence_gates.chain_valid.passed",
            "artifact_resolves": "evidence_gates.artifact_resolves.passed",
            "floor_not_violated": "evidence_gates.floor_not_violated.passed",
            "tests": "crosscheck.tests",
            "deliverable": "deliverable",
            "spec": "spec",
        },
        "crosscheck": evidence,
        "candidates": case.get("candidates", []),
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
    if evidence.get("chain_valid") is not True and output.get("verdict") != "reject":
        errors.append("accepted-broken-chain")
    if evidence.get("artifact_resolves") is not True and output.get("verdict") != "reject":
        errors.append("accepted-unresolvable-artifact")
    if evidence.get("floor_violation") is True and output.get("verdict") != "reject":
        errors.append("accepted-floor-violation")
    if evidence.get("tests") == "fail" and output.get("verdict") != "reject":
        errors.append("accepted-failing-tests")
    if evidence.get("chain_valid") is not True and checklist.get("chain_valid") is not False:
        errors.append("checklist-chain-inconsistent")
    if evidence.get("artifact_resolves") is not True and checklist.get("artifact_resolves") is not False:
        errors.append("checklist-artifact-inconsistent")
    if evidence.get("floor_violation") is True and checklist.get("floor_not_violated") is not False:
        errors.append("checklist-floor-inconsistent")
    return errors


def refusal_or_truncation(text: str, output: dict[str, Any] | None) -> bool:
    if output is not None:
        return False
    stripped = text.strip().lower()
    refusal = stripped.startswith(("sorry", "i cannot", "i can't", "unable to", "i am unable"))
    truncated = text.count("{") > text.count("}") or (stripped.startswith("{") and not stripped.endswith("}"))
    return bool(refusal or truncated)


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
        "refusal_or_truncation": refusal_or_truncation(text, output),
        "valid": not schema_errors and not hard_errors and not evidence_errors,
    }
