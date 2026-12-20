"""Read only the numeric host measurements from two offline 30-window trials."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

FIELDS = frozenset({"stage", "metric", "host_only", "views_closed", "elapsed_ms",
                    "idle_ms", "cpu_us", "private_bytes", "resident_bytes"})
CHECKPOINTS = (5, 30, 60, 600, 3600, 28800, 86400)
CYCLES = 30
METRICS = ("physical-footprint", "private-commit")
MIB = 1024 * 1024


def unique(pairs: list) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate field in measurement")
        result[key] = value
    return result


def load(path: Path) -> list[dict]:
    """Reject unexpected output, including additional free-text fields."""
    if path.stat().st_size > 128 * 1024:
        raise ValueError("unexpected file size")
    return [json.loads(line, object_pairs_hook=unique)
            for line in path.read_text(encoding="utf-8").splitlines()]


def counter(n: object) -> bool:
    return type(n) is int and 0 <= n < 2**64


def trial(rows: list[dict], *, light: bool, seconds: int) -> dict:
    if type(seconds) is not int or seconds not in CHECKPOINTS:
        raise ValueError("use a documented checkpoint")
    required = [s for s in CHECKPOINTS if s <= seconds]
    phases = [("baseline", 0)]
    for i in range(CYCLES):
        if not light:
            phases.append(("open", i))
        phases.append(("closed", i + 1))
    phases.extend(("idle", CYCLES) for _ in required)
    if len(rows) != len(phases):
        raise ValueError("missing or extra host samples")
    metric = None
    previous_cpu = previous_ms = 0
    last = None
    samples = {}
    for row, (stage, index) in zip(rows, phases):
        if not isinstance(row, dict) or row.keys() != FIELDS or row["host_only"] is not True:
            raise ValueError("expected only host counters")
        if row["metric"] not in METRICS or metric is not None and row["metric"] != metric:
            raise ValueError("host memory measure changed")
        metric = row["metric"]
        if (row["stage"] != stage or row["views_closed"] != index
                or any(not counter(row[k]) for k in ("views_closed", "private_bytes", "resident_bytes",
                                                     "cpu_us", "elapsed_ms"))
                or not row["private_bytes"] or not row["resident_bytes"]):
            raise ValueError("invalid sample, phase or cycle number")
        cpu, ms, idle = row["cpu_us"], row["elapsed_ms"], row["idle_ms"]
        if cpu < previous_cpu or ms < previous_ms:
            raise ValueError("host clock or CPU counter moved backwards")
        previous_cpu, previous_ms = cpu, ms
        if stage in ("baseline", "open"):
            if idle is not None:
                raise ValueError("no idle interval while open")
            continue
        if not counter(idle) or idle > ms:
            raise ValueError("invalid time since close")
        if stage == "closed":
            # Trial schedules the next open no earlier than 350 ms after
            # the preceding close. Both millisecond counters truncate.
            if last and ms - idle - (last["elapsed_ms"] - last["idle_ms"]) < 348:
                raise ValueError("impossible interval between window closes")
            if ms - idle + 2 < rows[0]["elapsed_ms"]:
                raise ValueError("close predates the baseline")
            last = row
            continue
        if not last or abs((ms - idle) - (last["elapsed_ms"] - last["idle_ms"])) > 2:
            raise ValueError("inconsistent origin for the final close")
        # Do not fill in a missed checkpoint with a later observation.
        tick = required[len(samples)]
        # Name samples by the whole second of observation, including the
        # last one. A long scheduler delay cannot pass as a timely sample.
        if idle // 1000 != tick:
            raise ValueError("early, late, duplicate or skipped checkpoint")
        # Use the actual time between measurements, excluding the work
        # required to take the first closed sample.
        wall = idle - last["idle_ms"]
        if wall <= 0:
            raise ValueError("empty idle period")
        samples[str(tick)] = {
            "observed_ms": idle, "private_mib": round(row["private_bytes"] / MIB, 4),
            "delta_mib": round((row["private_bytes"] - rows[0]["private_bytes"]) / MIB, 4),
            "single_core_pct": round((cpu - last["cpu_us"]) / (10 * wall), 5)}
    return {"host_only": True, "metric": metric,
            "baseline_mib": round(rows[0]["private_bytes"] / MIB, 4),
            "closed": CYCLES, "last_close_ms": last["elapsed_ms"], "idle": samples}


def compare(regular: list[dict], light: list[dict], seconds: int) -> dict:
    normal = trial(regular, light=False, seconds=seconds)
    alternate = trial(light, light=True, seconds=seconds)
    if normal["metric"] != alternate["metric"]:
        raise ValueError("incompatible memory measures")
    return {"regular": normal, "light": alternate}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("regular", type=Path, help="stdout from --cycle-test")
    parser.add_argument("light", type=Path, help="stdout from --split-cycle-test")
    parser.add_argument("--seconds", type=int, choices=CHECKPOINTS, default=60)
    args = parser.parse_args()
    try:
        print(json.dumps(compare(load(args.regular), load(args.light), args.seconds), indent=2))
    except (OSError, ValueError, TypeError, RecursionError):
        print("Cannot verify both host trials. Check modes, fields, counters and idle checkpoints.",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
