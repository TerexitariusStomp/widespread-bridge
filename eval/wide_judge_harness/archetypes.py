from __future__ import annotations

import argparse
import json
from collections import defaultdict
from pathlib import Path
from typing import Any

from .stats import classification_metrics

MECHANISMS = [
    "client-as-evaluator",
    "optimistic-challenge-only",
    "single-discretionary-evaluator",
    "naive-majority-panel",
    "minority-veto-panel",
    "weighted-majority-panel",
    "certified-post-trained-panel",
]


def load_predictions(paths: list[str]) -> list[dict[str, Any]]:
    rows = []
    for path in paths:
        with open(path, encoding="utf-8") as f:
            for n, line in enumerate(f, 1):
                if not line.strip():
                    continue
                row = json.loads(line)
                for key in ("id", "label", "seat", "prediction"):
                    if key not in row:
                        raise ValueError(f"{path}:{n}: missing {key}")
                rows.append(row)
    return rows


def valid_accept(row: dict[str, Any], evidence_floor: float = 0.99) -> bool:
    return (row.get("prediction") == "accept" and bool(row.get("schema_valid", True))
            and float(row.get("evidence_support", 1.0)) >= evidence_floor)


def aggregate(mechanism: str, votes: list[dict[str, Any]]) -> str:
    """Local mechanism archetypes, not copies of competitor production systems."""
    if mechanism in ("client-as-evaluator", "optimistic-challenge-only"):
        return "accept"
    seats = sorted({str(v["seat"]) for v in votes})
    by_seat = {seat: next(v for v in votes if str(v["seat"]) == seat) for seat in seats}
    ordered = [by_seat[s] for s in seats]
    if mechanism == "single-discretionary-evaluator":
        return "accept" if valid_accept(ordered[0], 0.0) else "reject"
    accepts = sum(1 for v in ordered if valid_accept(v, 0.0))
    if mechanism == "naive-majority-panel":
        return "accept" if accepts > len(ordered) / 2 else "reject"
    if mechanism == "minority-veto-panel":
        return "accept" if ordered and accepts == len(ordered) else "reject"
    if mechanism == "weighted-majority-panel":
        weights = [max(0.01, float(v.get("seat_weight", v.get("evidence_support", 1.0)))) for v in ordered]
        yes = sum(w for v, w in zip(ordered, weights) if valid_accept(v, 0.0))
        return "accept" if yes > sum(weights) / 2 else "reject"
    if mechanism == "certified-post-trained-panel":
        certified = [v for v in ordered if v.get("certified", True)]
        return "accept" if certified and all(valid_accept(v) for v in certified) else "reject"
    raise ValueError(f"unknown mechanism {mechanism}")


def compare(rows: list[dict[str, Any]]) -> dict[str, Any]:
    groups: dict[str, list[dict[str, Any]]] = defaultdict(list)
    labels = {}
    for row in rows:
        groups[str(row["id"])].append(row)
        labels[str(row["id"])] = row["label"]
    mechanisms = {}
    for mechanism in MECHANISMS:
        predictions = [{
            **groups[case_id][0],
            "label": labels[case_id],
            "prediction": aggregate(mechanism, groups[case_id]),
            "mechanism": mechanism,
        } for case_id in sorted(groups)]
        mechanisms[mechanism] = {
            **classification_metrics(predictions),
            "archetype": True,
            "production_competitor_measurement": False,
        }
    return {"schema": "wide-judge-archetype-comparison/1", "cases": len(groups), "mechanisms": mechanisms}


def self_test() -> None:
    rows = []
    for case, label, votes in [
        ("a", "accept", [("s1", "accept"), ("s2", "accept"), ("s3", "reject")]),
        ("b", "reject", [("s1", "accept"), ("s2", "reject"), ("s3", "reject")]),
    ]:
        rows += [{"id": case, "cluster": case, "label": label, "seat": s, "prediction": p,
                  "schema_valid": True, "evidence_support": 1.0} for s, p in votes]
    out = compare(rows)
    assert out["mechanisms"]["naive-majority-panel"]["balanced_accuracy"] == 1.0
    assert out["mechanisms"]["client-as-evaluator"]["tnr"] == 0.0
    assert out["mechanisms"]["certified-post-trained-panel"]["tpr"] == 0.0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="Compare local judge-settlement mechanism archetypes")
    p.add_argument("predictions", nargs="*", help="JSONL rows with id,label,seat,prediction")
    p.add_argument("--self-test", action="store_true")
    p.add_argument("--out", default="")
    args = p.parse_args(argv)
    if args.self_test:
        self_test()
        print("archetype comparison self-test ok")
        return 0
    if not args.predictions:
        p.error("at least one predictions JSONL is required")
    result = compare(load_predictions(args.predictions))
    text = json.dumps(result, indent=2, sort_keys=True)
    if args.out:
        Path(args.out).write_text(text + "\n", encoding="utf-8")
    print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
