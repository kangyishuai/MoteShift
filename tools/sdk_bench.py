"""Measure the cost of changing only SDKROOT between Apple Silicon dev builds.

Offline, disposable directories. Use the system Python with SDKROOT unset in
the launching shell. Never unset an explicit SDK for ordinary project work.
"""

from __future__ import annotations

import argparse
import contextlib
from decimal import Decimal
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile

if __package__:
    from . import build_bench as bench
    from .build_report import PACKAGES, unique
else:
    import build_bench as bench
    from build_report import PACKAGES, unique

CONFIGS = ("mixed", "consistent")
KEYS = ("schema", "revision", "lock", "rustc", "cargo", "host", "deployment", "jobs")


def order(index: int) -> tuple[str, ...]:
    return CONFIGS if index % 2 else CONFIGS[::-1]


def toolchain(source: Path, env: dict) -> dict:
    compiler = bench.fetch(["rustc", "-vV"], source, env)
    return {"rustc": compiler.splitlines()[0], "cargo": bench.fetch(["cargo", "-V"], source, env),
            "host": compiler.split("host: ")[1].splitlines()[0],
            "lock": hashlib.sha256((source / "Cargo.lock").read_bytes()).hexdigest()}


def measure(revision: str, rounds: int) -> dict:
    if not 3 <= rounds <= 10 or platform.system() != "Darwin" or platform.machine() != "arm64":
        raise ValueError("Measure 3 to 10 rounds on Apple Silicon macOS")
    commit = bench.revision(bench.ROOT, revision)
    sdk = os.environ.get("SDKROOT")
    deployment = os.environ.get("MACOSX_DEPLOYMENT_TARGET", "")
    if (not sdk or not Path(sdk).is_absolute() or not Path(sdk).is_dir()
            or not re.fullmatch(r"[0-9]+\.[0-9]+", deployment)
            or sdk != bench.fetch(["/usr/bin/xcrun", "--sdk", "macosx", "--show-sdk-path"], bench.ROOT)):
        raise ValueError("Use the default Apple SDK and an explicit deployment target")
    result = {"schema": 1, "revision": commit, "deployment": deployment, "jobs": 2,
              "warmup": {}, "pairs": []}
    caches = {}
    with contextlib.ExitStack() as stack:
        for mode in CONFIGS:
            root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="mote-build-"))).resolve()
            src = bench.checkout(bench.ROOT, commit, root)
            env = bench.environment(root / "cargo", root / "build", 2)
            bench.copy_registry(bench.ROOT, root / "cargo")
            if env.get("SDKROOT") != sdk or env.get("MACOSX_DEPLOYMENT_TARGET") != deployment:
                raise ValueError("SDK environment changed")
            for k, v in toolchain(src, env).items():
                if result.setdefault(k, v) != v:
                    raise ValueError("Compiler or source changed")
            caches[mode] = (src, env)
            result["warmup"][mode] = bench.timed(src, env, [], "build", ["--workspace"], f"{mode} setup")
        for index in range(1, rounds + 1):
            for mode in order(index):
                src, common = caches[mode]
                direct = common.copy()
                if mode == "mixed":
                    direct.pop("SDKROOT")
                row = {"round": index, "mode": mode}
                for phase, env in (("shell", direct), ("python", common)):
                    row[phase] = bench.timed(src, env, [], "build", ["--workspace"], f"{index} {mode} {phase}")
                result["pairs"].append(row)
    return result


def valid_step(step: dict, full: bool) -> bool:
    if not isinstance(step, dict) or set(step) != {"seconds", "compiled", "workspace"}:
        return False
    count, members, seconds = step["compiled"], step["workspace"], step["seconds"]
    return (type(count) is int and isinstance(members, list) and all(isinstance(x, str) for x in members)
            and members == sorted(set(members)) and set(members) <= PACKAGES and count >= len(members)
            and type(seconds) in (float, int) and math.isfinite(seconds) and seconds > 0
            and (not full or set(members) == PACKAGES and count > len(PACKAGES)))


def summarize(data: dict, rounds: int) -> dict:
    if (not isinstance(data, dict) or set(data) != set(KEYS) | {"pairs", "warmup"}
            or type(rounds) is not int or not 3 <= rounds <= 10
            or type(data["schema"]) is not int or data["schema"] != 1
            or type(data["jobs"]) is not int or data["jobs"] != 2 or data["host"] != "aarch64-apple-darwin"
            or not re.fullmatch("[0-9a-f]{40}", data["revision"])
            or not re.fullmatch("[0-9a-f]{64}", data["lock"])
            or not re.fullmatch(r"[0-9]+\.[0-9]+", data["deployment"])
            or any(not re.fullmatch(k + r" [0-9.]+ \([0-9a-f]+ [0-9-]+\)", data[k]) for k in ("rustc", "cargo"))):
        raise ValueError("Unrecognized SDK build conditions")
    warm = data["warmup"]
    if (not isinstance(warm, dict) or set(warm) != set(CONFIGS) or
            not all(valid_step(s, True) for s in warm.values())
            or len({s["compiled"] for s in warm.values()}) != 1):
        raise ValueError("Both configurations need matching clean builds")
    expected = [(i, mode) for i in range(1, rounds + 1) for mode in order(i)]
    pairs = data["pairs"]
    if not isinstance(pairs, list) or len(pairs) != len(expected):
        raise ValueError("Incomplete SDK rounds")
    measured = {mode: [] for mode in CONFIGS}
    for row, (index, mode) in zip(pairs, expected):
        if (not isinstance(row, dict) or set(row) != {"round", "mode", "shell", "python"}
                or type(row["round"]) is not int or row["round"] != index or row["mode"] != mode
                or any(not valid_step(row[k], False) or row[k]["compiled"] > warm[mode]["compiled"]
                       for k in ("shell", "python"))):
            raise ValueError("Mismatched SDK pair or unexpected ordering")
        # Keep equal sums at the recorded precision equal (0.1 + 0.2 vs 0.15 + 0.15).
        measured[mode].append(Decimal(str(row["shell"]["seconds"])) + Decimal(str(row["python"]["seconds"])))
    before, after = [statistics.median(measured[k]) for k in CONFIGS]
    return {"rounds": rounds, "mixed_median_s": float(round(before, 5)),
            "consistent_median_s": float(round(after, 5)),
            "reduction_pct": float(round(100 * (before - after) / before, 2)),
            "faster_rounds": sum(a < b for a, b in zip(measured["consistent"], measured["mixed"]))}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--revision", help="trusted local commit, for offline measurement only")
    action.add_argument("--verify", type=Path, help="summarize an existing report without invoking any compiler")
    parser.add_argument("--rounds", type=int, default=4)
    args = parser.parse_args()
    if args.verify:
        report = json.loads(args.verify.read_text(encoding="utf-8"), object_pairs_hook=unique)
        print(json.dumps(summarize(report, args.rounds), sort_keys=True))
    else:
        report = measure(args.revision, args.rounds)
        summarize(report, args.rounds)
        print(json.dumps(report, sort_keys=True, indent=2))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        print(f"SDK comparison stopped: {error}", file=sys.stderr)
        sys.exit(1)
