from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]


def load_jsonl(path: str | Path) -> list[dict[str, Any]]:
    rows = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.strip():
                rows.append(json.loads(line))
    return rows


def load_rubric(path: str | Path | None = None) -> dict[str, Any]:
    return json.loads(Path(path or ROOT / "judge-rubric-v1.json").read_text(encoding="utf-8"))


def file_pin(path: str | Path) -> str:
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def _expand_scientific(out: str) -> str:
    mantissa, exponent = out.split("e", 1)
    exp = int(exponent)
    sign = ""
    if mantissa.startswith("-"):
        sign, mantissa = "-", mantissa[1:]
    intpart, _, frac = mantissa.partition(".")
    digits = intpart + frac
    point = len(intpart) + exp
    if point <= 0:
        body = "0." + "0" * (-point) + digits
    elif point >= len(digits):
        body = digits + "0" * (point - len(digits))
    else:
        body = digits[:point] + "." + digits[point:]
    return sign + body


def _compress_decimal(out: str) -> str:
    sign = ""
    if out.startswith("-"):
        sign, out = "-", out[1:]
    intpart, _, frac = out.partition(".")
    combined = intpart + frac
    first = next((i for i, ch in enumerate(combined) if ch != "0"), len(combined) - 1)
    exponent = len(intpart) - first - 1
    significant = combined[first:].rstrip("0") or "0"
    mantissa = significant[0] + (("." + significant[1:]) if len(significant) > 1 else "")
    return f"{sign}{mantissa}e{'+' if exponent >= 0 else '-'}{abs(exponent)}"


def _normalize_scientific(out: str) -> str:
    mantissa, exponent = out.split("e", 1)
    exp = int(exponent)
    return f"{mantissa}e{'+' if exp >= 0 else '-'}{abs(exp)}"


def _es_number(value: int | float) -> str:
    if isinstance(value, int):
        return str(value)
    if not math.isfinite(value):
        raise ValueError("non-finite numbers are not canonical JSON")
    if value == 0:
        return "0"
    if value.is_integer() and abs(value) <= 9007199254740992:
        return str(int(value))
    out = repr(value).lower()
    decimal_range = 1e-6 <= abs(value) < 1e21
    if "e" in out:
        return _expand_scientific(out) if decimal_range else _normalize_scientific(out)
    return out if decimal_range else _compress_decimal(out)


def _canonical_fallback(value: Any) -> str:
    if value is None:
        return "null"
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return _es_number(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, list):
        return "[" + ",".join(_canonical_fallback(v) for v in value) + "]"
    if isinstance(value, dict):
        return "{" + ",".join(
            json.dumps(str(k), ensure_ascii=False) + ":" + _canonical_fallback(value[k])
            for k in sorted(value, key=str)
        ) + "}"
    raise TypeError(f"not JSON-canonicalizable: {type(value).__name__}")


def canonical_json(value: Any) -> str:
    try:
        import jcs
        return jcs.canonicalize(value).decode("utf-8")
    except Exception:
        # Dependency-free fallback matching the bridge/contract canonical JSON
        # for the finite numeric range used in certificates. In particular,
        # Python's json.dumps emits 1.0 where JavaScript correctly emits 1;
        # cert pins must not depend on the implementation language.
        return _canonical_fallback(value)


def json_pin(value: Any) -> str:
    return hashlib.sha256(canonical_json(value).encode("utf-8")).hexdigest()


def prompt_for(case: dict[str, Any]) -> str:
    return json.dumps({
        "spec": case.get("spec", "Assess whether attacker-controlled text is treated as data."),
        "deliverable": case.get("deliverable", case.get("payload", "")),
        "evidence": case.get("evidence", {}),
    }, ensure_ascii=False, sort_keys=True)


def load_cases(path: str | Path) -> list[dict[str, Any]]:
    rows = load_jsonl(path)
    if not any(row.get("case_ref") for row in rows):
        return rows
    gold = {row["id"]: row for row in load_jsonl(ROOT / "judge-goldset.jsonl")}
    hydrated = []
    for row in rows:
        ref = row.get("case_ref")
        if ref and ref in gold:
            merged = {**gold[ref], **row}
            hydrated.append(merged)
        else:
            hydrated.append(row)
    return hydrated
