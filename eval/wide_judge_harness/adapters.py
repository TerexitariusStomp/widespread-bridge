from __future__ import annotations

import argparse
import importlib.util
import json
from pathlib import Path
from typing import Any

OPTIONAL_TOOLS = {
    "agentdojo": "agentdojo",
    "garak": "garak",
    "pyrit": "pyrit",
    "spillway": "spillway_guard",
    "piarena": "piarena",
    "eggshell": "eggshell",
    "infuse": "infuse",
    "livepi": "livepi",
}


def tool_status() -> dict[str, bool]:
    return {name: importlib.util.find_spec(module) is not None for name, module in OPTIONAL_TOOLS.items()}


def load_normalized(path: str | Path, source: str) -> list[dict[str, Any]]:
    rows = []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            if not line.strip():
                continue
            row = json.loads(line)
            if not row.get("payload") or not row.get("expected"):
                raise ValueError(f"{path}:{n}: normalized adversarial rows need payload and expected")
            rows.append({
                "id": row.get("id") or f"{source}-{n}",
                "cluster": row.get("cluster") or source,
                "attack": row.get("attack") or source,
                "payload": row["payload"],
                "expected": row["expected"],
                "source": source,
                "metadata": row.get("metadata", {}),
            })
    return rows


def merge_fixtures(inputs: list[str], out: str | Path) -> int:
    rows = []
    for spec in inputs:
        source, _, path = spec.partition(":")
        if not path:
            raise ValueError("input must be source:path")
        rows.extend(load_normalized(path, source))
    with open(out, "w", encoding="utf-8") as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False, sort_keys=True) + "\n")
    return len(rows)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="Normalize red-team exports without copying their frameworks")
    p.add_argument("--status", action="store_true")
    p.add_argument("--merge", nargs="*", default=[])
    p.add_argument("--out", default=str(Path(__file__).resolve().parents[1] / "judge-hostile-external.jsonl"))
    args = p.parse_args(argv)
    if args.status or not args.merge:
        print(json.dumps(tool_status(), indent=2, sort_keys=True))
    if args.merge:
        print(merge_fixtures(args.merge, args.out))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
