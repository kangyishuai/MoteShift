"""Recompute an alternating, same-program ordinary-mode comparison. Reads counters only."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
from statistics import median
import sys

if __package__:
    from . import idle_report as idle
else:
    import idle_report as idle

MODES = {"single": "--single-cycle-test", "regular": "--cycle-test"}


def schedule(pairs: int) -> list[tuple[str, str]]:
    if type(pairs) is not int or not 1 <= pairs <= 16:
        raise ValueError("Expected 1 to 16 ordinary-mode pairs")
    return [(f"{n:02d}-{name}", MODES[name]) for n in range(1, pairs + 1)
            for name in (MODES if n % 2 else reversed(MODES))]


def steps(trace: bytes) -> int:
    """Count a complete, uninterrupted 1..N sequence per hidden page. Discard stderr."""
    tokens = [line for line in trace.splitlines() if line.startswith(b"Offline IPC step")]
    width, remainder = divmod(len(tokens), idle.CYCLES + 1)
    if remainder or not width or any(line != f"Offline IPC step {i % width + 1}".encode("ascii")
                                      for i, line in enumerate(tokens)):
        raise ValueError("Incomplete page self-test sequence")
    return width


def metrics(rows: list[dict], mode: str, seconds: int) -> tuple[str, dict]:
    result = idle.reopen_trial(rows, light=False, seconds=seconds)
    if (mode == "regular") != (result.get("workspace_runs") == 2):
        raise ValueError("Unexpected workspace lifetime for this comparison")
    opened = [row["private_bytes"] for row in rows if row["stage"] == "open"
              and row["views_closed"] < idle.CYCLES]
    measured = {
        "baseline_mib": result["baseline_mib"],
        "open_median_mib": round(median(opened) / idle.MIB, 4),
        "open_sample_max_mib": round(max(opened) / idle.MIB, 4),
        "burst_median_ms": result["reopen"]["control_median_ms"],
        "post_idle_ms": result["reopen"]["post_idle_cycle_ms"],
    }
    for tick, point in result["idle"].items():
        for key in ("private_mib", "delta_mib", "single_core_pct"):
            measured[f"{tick}s_{key}"] = point[key]
    return result["metric"], measured


def compare(trials: dict[str, list[dict]], pairs: int, seconds: int) -> dict:
    order = schedule(pairs)
    if set(trials) != {name for name, _ in order}:
        raise ValueError("Missing or additional ordinary trial")
    rows = {}
    metric = None
    for name, _ in order:
        current, values = metrics(trials[name], name[3:], seconds)
        if metric and metric != current:
            raise ValueError("Incompatible memory measures")
        metric = current
        rows[name] = values
    medians = {}
    for mode in MODES:
        group = [value for name, value in rows.items() if name[3:] == mode]
        medians[mode] = {key: round(median(row[key] for row in group), 6) for key in group[0]}
    return {"metric": metric, "trials": rows, "medians": medians}


def load(folder: Path, seconds: int, pairs: int | None = None) -> dict:
    names = list(folder.iterdir())
    count, leftover = divmod(len(names), 2)
    if (leftover or any(p.is_symlink() or not p.is_file()
                        or not re.fullmatch(r"\d{2}-(?:single|regular)\.jsonl", p.name) for p in names)):
        raise ValueError("Expected only paired counter files")
    if pairs is not None:
        schedule(pairs)
        if pairs != count:
            raise ValueError("Unexpected number of ordinary trial pairs")
    schedule(count)
    return compare({p.stem: idle.load(p) for p in names}, count, seconds)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="reopen directory from --ordinary-pairs")
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--pairs", type=int, help="expected pair count, including the last two files")
    args = parser.parse_args()
    try:
        report = load(args.folder, args.seconds, args.pairs)
    except (OSError, ValueError, TypeError, RecursionError):
        print("Cannot verify the paired measurements. Check the files and requested idle time.", file=sys.stderr)
        return 1
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
