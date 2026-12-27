"""Recompute a two-minute live tray observation. Offline counters only."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from statistics import median
import sys

if __package__:
    from .idle_report import MIB, counter, unique
else:
    from idle_report import MIB, counter, unique

SECOND = 1_000_000_000
STEP = 5 * SECOND
COUNT = 25
LIMIT = 64 * 1024
ROLES = {"mac": {"tray", "renderer", "network", "gpu", "web_support", "web_other", "other"},
         "windows": {"tray", "web", "other"}}
FIELDS = {"members", "elapsed_ns", "awake_ns", "cpu_ns", "started", "exited", "changed", "parts"}


def decode(raw: bytes) -> list[dict]:
    if not isinstance(raw, bytes) or len(raw) > LIMIT:
        raise ValueError("Unexpected counter size")
    rows = [json.loads(line, object_pairs_hook=unique) for line in raw.decode("utf-8").splitlines()]
    if len(rows) != COUNT:
        raise ValueError("Missing or extra checkpoints")
    return rows


def load(path: Path, platform: str, *, window=False, transition=False) -> dict:
    with path.open("rb") as stream:
        return summarize(decode(stream.read(LIMIT + 1)), platform, window=window, transition=transition)


def _parts(row: dict, platform: str, window: bool) -> tuple[int, int | None, dict]:
    parts = row["parts"]
    if (not isinstance(parts, dict) or "tray" not in parts
            or not parts.keys() <= ROLES[platform] | {"workspace"}):
        raise ValueError("Wrong role or unexpected open workspace")
    counts = {}
    total = private = 0
    measured = True
    for key, part in parts.items():
        if (not isinstance(part, dict) or part.keys() != {"count", "memory", "private_ws"}
                or not counter(part["count"]) or not 1 <= part["count"] <= 65536
                or not counter(part["memory"]) or part["memory"] == 0):
            raise ValueError("Invalid process count or missing memory")
        counts[key] = part["count"]
        total += part["memory"]
        ws = part["private_ws"]
        if ws is None:
            measured = False
        elif platform == "windows" and counter(ws) and ws > 0:
            private += ws
        else:
            raise ValueError("Incorrect working set field")
    if counts.get("workspace", 0) != int(window):
        raise ValueError("Expected exactly the selected workspace state")
    if counts["tray"] != 1 or sum(counts.values()) != row["members"]:
        raise ValueError("Incomplete application tree")
    return total, private if measured else None, counts


def _range(values: list[int]) -> list[float]:
    return [round(value / MIB, 4) for value in (min(values), median(values), max(values))]


def summarize(rows: list[dict], platform: str, *, window=False, transition=False) -> dict:
    """Use observed elapsed time and one CPU ledger including retired processes."""
    if (type(window) is not bool or type(transition) is not bool or window and transition
            or platform not in ROLES or not isinstance(rows, list) or len(rows) != COUNT):
        raise ValueError("Wrong platform or sample count")
    usage, ws, participants = [], [], []
    previous = None
    for i, row in enumerate(rows):
        if (not isinstance(row, dict) or row.keys() != FIELDS or type(row["changed"]) is not bool
                or any(not counter(row[key]) for key in FIELDS - {"parts", "changed"})):
            raise ValueError("Expected anonymous tray counters only")
        elapsed = row["elapsed_ns"]
        if (abs(elapsed - i * STEP) >= SECOND or abs(elapsed - row["awake_ns"]) >= SECOND
                or previous and row["awake_ns"] <= previous["awake_ns"]):
            raise ValueError("Checkpoints skipped or sleep interrupted the observation")
        expected = isinstance(row["parts"], dict) and "workspace" in row["parts"] if transition else window
        memory, working_set, roles = _parts(row, platform, expected)
        if not previous:
            if any(row[key] for key in FIELDS - {"parts", "members"}):
                raise ValueError("First counter is not a baseline")
        else:
            births, deaths = (row[k] - previous[k] for k in ("started", "exited"))
            additions = sum(max(0, n - participants[-1].get(role, 0)) for role, n in roles.items())
            if (min(births, deaths) < 0 or previous["members"] + births - deaths != row["members"]
                    or row["cpu_ns"] < previous["cpu_ns"] or additions > births
                    or not row["changed"] and participants[-1] != roles
                    or row["changed"] and births + deaths == 0):
                raise ValueError("Unaccounted process turnover or CPU reset")
        usage.append(memory)
        ws.append(working_set)
        participants.append(roles)
        previous = row
    if transition:
        active = [i for i, p in enumerate(participants) if "workspace" in p]
        if (len(active) < 2 or active[0] < 2 or active[-1] >= COUNT - 1
                or active != list(range(active[0], active[-1] + 1))):
            raise ValueError("Expected one bounded workspace interval, not a tray trial")
        first, last = active[0], active[-1]
        # Do not label this entire mixed observation as idle. Its final
        # sample may have no independent elapsed interval to price CPU.
        return {"scope": "transition",
                "before": _summary(platform, rows[:first], usage[:first], ws[:first], participants[:first]),
                "first_minute": _summary(platform, rows[:13], usage[:13], ws[:13], participants[:13])
                if first >= 13 else None,
                "open": _summary(platform, rows[first:last + 1], usage[first:last + 1],
                                 ws[first:last + 1], participants[first:last + 1]),
                "after": _summary(platform, rows[last + 1:], usage[last + 1:], ws[last + 1:],
                                  participants[last + 1:])}
    return {"scope": "workspace" if window else "tray", **_summary(platform, rows, usage, ws, participants)}


def _summary(platform, rows, usage, ws, participants):
    first, last = rows[0], rows[-1]
    elapsed = last["elapsed_ns"] - first["elapsed_ns"]
    cpu = last["cpu_ns"] - first["cpu_ns"]
    return {
        "samples": len(rows),
        "metric": "physical-footprint" if platform == "mac" else "private-commit",
        "member_range": [min(r["members"] for r in rows), max(r["members"] for r in rows)],
        "started": last["started"] - first["started"], "exited": last["exited"] - first["exited"],
        "memory_mib": _range(usage), "private_ws_mib": _range(ws) if None not in ws else None,
        "elapsed_seconds": round(elapsed / SECOND, 3),
        "cpu_ms": round(cpu / 1_000_000, 4) if elapsed else None,
        "cpu_one_core_pct": round(100 * cpu / elapsed, 6) if elapsed else None,
        "roles": sorted(set().union(*participants)),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=sorted(ROLES))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--window", action="store_true", help="require a live workspace in every sample")
    mode.add_argument("--transition", action="store_true", help="separate an observed open/close from idle data")
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        reports = [load(path, args.platform, window=args.window, transition=args.transition) for path in args.files]
    except (OSError, ValueError, TypeError, RecursionError):
        print("Cannot verify the complete tray counters.", file=sys.stderr)
        return 1
    print(json.dumps(reports, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
