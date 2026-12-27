"""Read only the numeric host measurements from two offline 30-window trials."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

FIELDS = frozenset({"stage", "metric", "host_only", "views_closed", "elapsed_ms",
                    "idle_ms", "cpu_us", "private_bytes", "resident_bytes"})
WORKSPACE = frozenset({"workspace_run", "workspace_cpu_us", "workspace_private_bytes",
                       "workspace_resident_bytes"})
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


def decode(raw: bytes) -> list[dict]:
    """Use the same bounded UTF-8 input for packaged trials and saved counters."""
    if len(raw) > 128 * 1024:
        raise ValueError("unexpected file size")
    return [json.loads(line, object_pairs_hook=unique) for line in raw.decode("utf-8").splitlines()]


def load(path: Path) -> list[dict]:
    with path.open("rb") as source:
        return decode(source.read(128 * 1024 + 1))


def counter(n: object) -> bool:
    return type(n) is int and 0 <= n < 2**64


def workspace_totals(rows: list[dict], light: bool) -> bool:
    """For delayed release count both processes while live. Accept old single-host records."""
    tracked = bool(rows) and isinstance(rows[0], dict) and "workspace_run" in rows[0]
    if not tracked:
        if any(isinstance(row, dict) and row.keys() & WORKSPACE for row in rows):
            raise ValueError("missing initial workspace accounting")
        return False
    if light:
        raise ValueError("unexpected ordinary workspace in immediate mode")
    last_host = last_worker = 0
    retired = False
    for row in rows:
        if (not isinstance(row, dict) or row.keys() != FIELDS | WORKSPACE
                or any(not counter(row[key]) for key in WORKSPACE | {"cpu_us", "private_bytes",
                                                                      "resident_bytes", "views_closed"})):
            raise ValueError("incomplete foreground and resident counters")
        stage, n = row["stage"], row["views_closed"]
        # A complete run has one workspace throughout the burst and a
        # different one only for the optional post-idle window.
        expected = 0
        if stage in ("open", "closed"):
            expected = 1 if n + int(stage == "open") <= CYCLES else 2
        if row["workspace_run"] != expected:
            raise ValueError("wrong workspace lifetime")
        for field in ("private_bytes", "resident_bytes"):
            value = row["workspace_" + field]
            if bool(expected) != bool(value) or value >= row[field]:
                raise ValueError("missing or invalid workspace contribution")
        worker = row["workspace_cpu_us"]
        host = row["cpu_us"] - worker
        if (host < last_host or worker < last_worker or stage == "baseline" and worker
                or stage == "idle" and retired and worker != last_worker):
            raise ValueError("inconsistent workspace CPU accounting")
        last_host, last_worker = host, worker
        retired |= stage == "idle"
    return True


def sample(row, stage, index, metric, previous_cpu, previous_ms, tracked):
    expected = FIELDS | WORKSPACE if tracked else FIELDS
    if not isinstance(row, dict) or row.keys() != expected or row["host_only"] is not True:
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
    return metric, cpu, ms, idle


def trial(rows: list[dict], *, light: bool, seconds: int) -> dict:
    if type(seconds) is not int or not CHECKPOINTS[0] <= seconds <= CHECKPOINTS[-1]:
        raise ValueError("expected an idle period of 5 to 86400 seconds")
    required = [s for s in CHECKPOINTS if s < seconds] + [seconds]
    phases = [("baseline", 0)]
    for i in range(CYCLES):
        if not light:
            phases.append(("open", i))
        phases.append(("closed", i + 1))
    phases.extend(("idle", CYCLES) for _ in required)
    if len(rows) != len(phases):
        raise ValueError("missing or extra host samples")
    tracked = workspace_totals(rows, light)
    metric = None
    previous_cpu = previous_ms = 0
    last = None
    opened_ms = None
    samples = {}
    for row, (stage, index) in zip(rows, phases):
        metric, cpu, ms, idle = sample(row, stage, index, metric, previous_cpu, previous_ms, tracked)
        previous_cpu, previous_ms = cpu, ms
        if stage in ("baseline", "open"):
            if stage == "open":
                opened_ms = ms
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
            if opened_ms is not None and ms - idle + 2 < opened_ms:
                raise ValueError("close predates its open sample")
            if last and ms - idle + 2 < last["elapsed_ms"]:
                raise ValueError("close predates the previous host measurement")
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
    return {**({"workspace_runs": 1} if tracked else {}), "host_only": True, "metric": metric,
            "baseline_mib": round(rows[0]["private_bytes"] / MIB, 4),
            "closed": CYCLES, "last_close_ms": last["elapsed_ms"], "idle": samples}


def compare(regular: list[dict], light: list[dict], seconds: int) -> dict:
    normal = trial(regular, light=False, seconds=seconds)
    alternate = trial(light, light=True, seconds=seconds)
    if normal["metric"] != alternate["metric"]:
        raise ValueError("incompatible memory measures")
    return {"regular": normal, "light": alternate}


def reopen_trial(rows: list[dict], *, light: bool, seconds: int) -> dict:
    """Require the original trial plus exactly one complete post-idle cycle."""
    extra = 2 if light else 3
    before, after = rows[:-extra], rows[-extra:]
    result = trial(before, light=light, seconds=seconds)
    tracked = workspace_totals(rows[:-1], light)
    if tracked:
        result["workspace_runs"] = 2
    previous_ms, previous_cpu = before[-1]["elapsed_ms"], before[-1]["cpu_us"]
    extra_phases = [] if light else [("open", CYCLES)]
    for row, (stage, index) in zip(after, [*extra_phases, ("closed", CYCLES + 1)]):
        _, previous_cpu, previous_ms, idle = sample(row, stage, index, result["metric"], previous_cpu, previous_ms, tracked)
        if stage == "open" and idle is not None:
            raise ValueError("extra open cannot be idle")
        if stage == "closed" and (not counter(idle) or idle > previous_ms):
            raise ValueError("invalid final close")
    marker = after[-1]
    if (not isinstance(marker, dict) or marker.keys() != {"stage", "views_closed", "host_only", "intervals_us"}
            or marker["stage"] != "reopened" or marker["host_only"] is not True
            or not counter(marker["views_closed"]) or marker["views_closed"] != CYCLES + 1):
        raise ValueError("missing post-idle confirmation")
    intervals = marker["intervals_us"]
    if not isinstance(intervals, list) or len(intervals) != CYCLES:
        raise ValueError("expected every complete cycle after initial launch")

    closes = [row for row in rows[:-1] if row["stage"] == "closed"]
    opens = [row for row in rows[:-1] if row["stage"] == "open"]
    previous_end = (closes[0]["elapsed_ms"] - closes[0]["idle_ms"]) * 1000
    durations = []
    for i, pair in enumerate(intervals, 1):
        if not isinstance(pair, list) or len(pair) != 2 or not all(counter(n) for n in pair):
            raise ValueError("expected start and finish in microseconds")
        start, end = pair
        # Millisecond counters truncate independently. The first end is
        # reconstructed from two such counters. Every later pair is exact.
        if (start - previous_end < (348000 if i == 1 else 350000) or end <= start
                or start // 1000 < closes[i - 1]["elapsed_ms"]):
            raise ValueError("invalid opening interval")
        if abs(end // 1000 - (closes[i]["elapsed_ms"] - closes[i]["idle_ms"])) > 2:
            raise ValueError("different close origin")
        if not light and not start // 1000 <= opens[i]["elapsed_ms"] <= end // 1000:
            raise ValueError("open sample outside measured cycle")
        if i == CYCLES:
            waited = start - previous_end
            if waited // 1000000 != seconds or start // 1000 < before[-1]["elapsed_ms"]:
                raise ValueError("reopening does not follow the final idle checkpoint")
        durations.append(end - start)
        previous_end = end
    controls = sorted(durations[:-1])

    def rank(percent: int) -> float:
        # Nearest rank among cycles 2..30 only. The last cycle stands alone.
        position = (len(controls) * percent + 99) // 100
        return controls[position - 1] / 1000

    result["reopen"] = {
        "total_closes": CYCLES + 1, "controls": len(controls),
        "control_min_ms": controls[0] / 1000, "control_median_ms": rank(50),
        "control_p95_ms": rank(95), "control_p99_ms": rank(99),
        "control_max_ms": controls[-1] / 1000, "actual_idle_ms": waited / 1000,
        "post_idle_cycle_ms": durations[-1] / 1000,
    }
    return result


def compare_reopens(regular: list[dict], light: list[dict], seconds: int) -> dict:
    normal = reopen_trial(regular, light=False, seconds=seconds)
    alternate = reopen_trial(light, light=True, seconds=seconds)
    if normal["metric"] != alternate["metric"]:
        raise ValueError("incompatible memory measures")
    return {"regular": normal, "light": alternate}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("regular", type=Path, help="stdout from --cycle-test")
    parser.add_argument("light", type=Path, help="stdout from --split-cycle-test")
    parser.add_argument("--seconds", type=int, default=60, help="requested idle time from 5 to 86400 seconds")
    parser.add_argument("--reopen", action="store_true", help="require and measure one extra post-idle cycle")
    args = parser.parse_args()
    try:
        inspect = compare_reopens if args.reopen else compare
        print(json.dumps(inspect(load(args.regular), load(args.light), args.seconds), indent=2))
    except (OSError, ValueError, TypeError, RecursionError):
        print("Cannot verify both host trials. Check modes, fields, counters and idle checkpoints.",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
