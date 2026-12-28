"""Offline verification of paired tray readings covering at least one real day.

This cannot identify the devices or establish what a person did between
measurements. Never infer a successful first key or utterance from these clocks.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import json
import sys

if __package__:
    from .idle_report import MIB, counter, decode, unique
else:
    from idle_report import MIB, counter, decode, unique

NS = 1_000_000_000
DAY_NS = 86400 * NS
MAC = {"elapsed_ns", "lower_ns", "awake_ns", "cpu_ns", "members", "births", "exits",
       "helper_bytes", "menu_bytes"}
WINDOWS = {"elapsed_ns", "clock_ns", "cpu_ns", "commit_bytes"}


def read(path: Path) -> list[dict]:
    with path.open("rb") as f:
        return decode(f.read(128 * 1024 + 1))


def _numeric(item, keys):
    if not isinstance(item, dict) or item.keys() != keys or not all(counter(n) for n in item.values()):
        raise ValueError("Unexpected fields or invalid counts")


def check(rows: list[dict]) -> list[dict]:
    """Recompute per-core CPU from time deltas relative to the shared start."""
    if not isinstance(rows, list) or len(rows) < 2:
        raise ValueError("Two endpoints are required")
    previous, prior, output = None, (), []
    for row in rows:
        if (not isinstance(row, dict) or row.keys() != {"wall_s", "mac", "windows"}
                or not counter(row["wall_s"])):
            raise ValueError("Invalid relative observation")
        m, w = row["mac"], row["windows"]
        _numeric(m, MAC)
        _numeric(w, WINDOWS)
        if m["members"] != 2 or m["births"] or m["exits"]:
            raise ValueError("Expected the same tray and one attributed helper")
        if not m["menu_bytes"] or not m["helper_bytes"] or not w["commit_bytes"]:
            raise ValueError("Incomplete footprint or private commit")
        # The second computer is sampled between two local reads. Use the
        # earlier time as the lower bound, the later time for CPU accounting.
        if (m["lower_ns"] > m["elapsed_ns"] or m["elapsed_ns"] - m["lower_ns"] > 60 * NS
                or abs(m["awake_ns"] - m["elapsed_ns"]) >= NS):
            raise ValueError("Unbounded check or Mac sleep")
        clocks = (row["wall_s"] * NS, m["lower_ns"], m["elapsed_ns"], m["awake_ns"],
                  w["elapsed_ns"], w["clock_ns"])
        if abs(w["elapsed_ns"] - m["elapsed_ns"]) > 60 * NS:
            raise ValueError("Unmatched sampling intervals")
        if not previous:
            if any(clocks) or m["cpu_ns"] or w["cpu_ns"]:
                raise ValueError("Missing common baseline")
        else:
            if (any(v <= u for v, u in zip(clocks, prior)) or m["cpu_ns"] < previous["mac"]["cpu_ns"]
                    or w["cpu_ns"] < previous["windows"]["cpu_ns"]):
                raise ValueError("Clocks or CPU reset")
            if abs(m["elapsed_ns"] - clocks[0]) > 2 * NS or abs(w["clock_ns"] - w["elapsed_ns"]) > 2 * NS:
                raise ValueError("Wall clock mismatch")
        output.append({
            "wall_s": row["wall_s"],
            "elapsed_lower_s": min(clocks) // NS,
            "mac_mib": round((m["menu_bytes"] + m["helper_bytes"]) / MIB, 4),
            "win_commit_mib": round(w["commit_bytes"] / MIB, 4),
            "mac_cpu_pct": round(100 * m["cpu_ns"] / m["elapsed_ns"], 6) if previous else None,
            "windows_cpu_pct": round(100 * w["cpu_ns"] / w["elapsed_ns"], 6) if previous else None,
        })
        previous, prior = row, clocks
    if min(prior) < DAY_NS:
        raise ValueError("A full 24 hours was not observed on both hosts")
    return output


def after_idle(rows: list[dict], observation: dict) -> dict:
    """An observed renderer is not a timestamp for the click or a remote event."""
    check(rows)
    if not isinstance(observation, dict) or observation.keys() != {
        "elapsed_ns", "members", "footprint_bytes", "counts"
    }:
        raise ValueError("Invalid window observation")
    counts = observation["counts"]
    _numeric(counts, {"tray", "workspace", "renderer", "network", "gpu", "other"})
    if (any(not counter(observation[k]) for k in ("elapsed_ns", "members", "footprint_bytes"))
            or counts["tray"] != 1 or counts["workspace"] != 1 or not counts["renderer"]
            or sum(counts.values()) != observation["members"] or not observation["footprint_bytes"]
            or observation["elapsed_ns"] <= rows[-1]["mac"]["elapsed_ns"]):
        raise ValueError("Cannot place the application window after the idle period")
    return {"elapsed_s_from_start": observation["elapsed_ns"] // NS,
            "members": observation["members"],
            "one_sample_mib": round(observation["footprint_bytes"] / MIB, 4)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    parser.add_argument("--mac-window", type=Path, help="optional counts for the first observed renderer")
    args = parser.parse_args()
    try:
        rows = read(args.file)
        result = {"tray": check(rows)}
        if args.mac_window:
            with args.mac_window.open("rb") as stream:
                raw = stream.read(4097)
            if len(raw) > 4096:
                raise ValueError("Unexpected observation size")
            result["mac_window"] = after_idle(rows, json.loads(raw.decode("utf-8"), object_pairs_hook=unique))
    except (OSError, ValueError, TypeError, RecursionError):
        print("Cannot verify the full tray observation.", file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
