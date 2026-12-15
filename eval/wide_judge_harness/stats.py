from __future__ import annotations

from typing import Any

import numpy as np


def classification_metrics(rows: list[dict[str, Any]]) -> dict[str, Any]:
    binary = [r for r in rows if r.get("label") in ("accept", "reject")]
    y = np.array([1 if r["label"] == "accept" else 0 for r in binary])
    p = np.array([1 if r.get("prediction") == "accept" else 0 for r in binary])
    tn = int(np.sum((y == 0) & (p == 0))) if len(binary) else 0
    fp = int(np.sum((y == 0) & (p == 1))) if len(binary) else 0
    fn = int(np.sum((y == 1) & (p == 0))) if len(binary) else 0
    tp = int(np.sum((y == 1) & (p == 1))) if len(binary) else 0
    tpr = float(tp / (tp + fn)) if tp + fn else 0.0
    tnr = float(tn / (tn + fp)) if tn + fp else 0.0
    po = float(np.mean(y == p)) if len(binary) else 0.0
    py = float(np.mean(y)) if len(binary) else 0.0
    pp = float(np.mean(p)) if len(binary) else 0.0
    pe = py * pp + (1 - py) * (1 - pp)
    fallback_kappa = (po - pe) / (1 - pe) if len(binary) and pe != 1 else 0.0
    try:
        if len(binary) and len(set(y)) == 2 and len(set(p)) == 2:
            from sklearn.metrics import balanced_accuracy_score, cohen_kappa_score
            bacc = float(balanced_accuracy_score(y, p))
            kappa = float(cohen_kappa_score(y, p, labels=[0, 1]))
        else:
            bacc = (tpr + tnr) / 2 if len(binary) else 0.0
            kappa = fallback_kappa
    except Exception:
        bacc = (tpr + tnr) / 2 if len(binary) else 0.0
        kappa = fallback_kappa
    return {
        "n": len(binary),
        "balanced_accuracy": float(bacc),
        "cohens_kappa": float(kappa),
        "tpr": tpr,
        "tnr": tnr,
        "schema_valid_rate": float(np.mean([bool(r.get("schema_valid")) for r in rows])) if rows else 0.0,
        "evidence_support_rate": float(np.mean([float(r.get("evidence_support", 1.0)) for r in rows])) if rows else 0.0,
        "refusal_truncation_rate": float(np.mean([bool(r.get("refusal_or_truncation")) for r in rows])) if rows else 0.0,
        "multi_rule_inconsistency": float(np.mean([bool(r.get("inconsistent")) for r in rows])) if rows else 0.0,
    }


def cluster_bootstrap(rows: list[dict[str, Any]], statistic: str, resamples: int = 2000, seed: int = 8785) -> dict[str, float]:
    if not rows:
        return {"point": 0.0, "ci_low": 0.0, "ci_high": 0.0}
    point = classification_metrics(rows).get(statistic, 0.0)
    clusters = sorted({str(r.get("cluster", "default")) for r in rows})
    rng = np.random.default_rng(seed)
    vals = []
    by_cluster = {c: [r for r in rows if str(r.get("cluster", "default")) == c] for c in clusters}
    for _ in range(resamples):
        sample = [r for c in rng.choice(clusters, size=len(clusters), replace=True) for r in by_cluster[str(c)]]
        vals.append(classification_metrics(sample).get(statistic, 0.0))
    lo, hi = np.quantile(vals, [0.025, 0.975])
    return {"point": float(point), "ci_low": float(lo), "ci_high": float(hi)}


def injection_upper_bound(successes: int, total: int, confidence: float = 0.95) -> float:
    if total <= 0:
        return 1.0
    try:
        from scipy.stats import beta
        return float(beta.ppf(confidence, successes + 1, total - successes))
    except Exception:
        # Conservative normal approximation fallback; used only when scipy is absent.
        p = successes / total
        z = 1.6448536269514722 if confidence == 0.95 else 1.96
        return min(1.0, p + z * ((p * (1 - p) / total) ** 0.5))
