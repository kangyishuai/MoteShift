"""Time two repository checks against a pinned local tree. Never push or change a real index."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile
import time

BASE = "13c921eda486772671fce54d7169af50393d0264"
TOOLS = Path(__file__).resolve().parent
FILES = ("contract_rules.py", "git_objects.py", "history.py", "project_checks.py", "repository_bench.py")
MODES = ("staged", "history")
SIDES = ("before", "after")
# Fixed by the public input commit, not inferred from an optimized run.
WORK = {
    "staged": dict(commits=0, paths=440, files=440, bytes=5785978, searches=880,
                   order_digest="2439d0ff4b11a7255debb6db3e8a26bcfdb157023e8718fefbda61590144eb7b"),
    "history": dict(commits=134, paths=41292, files=2471, bytes=55107229, searches=43897,
                    order_digest="709e921e8039b79bdafd4664dc00f1a39a095b07b902bffe2065e517dd5c4d58"),
}
# Isolate Python imports and counters for each measurement. Only run the
# fixed checkout's tools or the current tools. Never accept a script argument.
SAMPLE = """
import json, sys
sys.path.insert(0, sys.argv[1])
from repository_bench import sample
print(json.dumps(sample(*sys.argv[2:])))
"""


def sample(side: str, mode: str) -> dict:
    """Called in a fresh interpreter with an isolated repository as cwd."""
    sys.path.insert(0, str(Path.cwd() / "tools" if side == "before" else TOOLS))
    import history
    import project_checks as checks

    if history.checks is not checks:
        raise ValueError("Different policy modules")
    checks.ROOT = Path.cwd()
    processes = files = size = paths = searches = 0
    digest = hashlib.sha256()
    inspect, blocked, launch = checks.inspect_blob, checks.blocked_path, subprocess.Popen

    pattern = checks.SENSITIVE

    class Searches:
        def search(self, text):
            nonlocal searches
            # Include exactly what reached the content rule, notably each
            # commit's metadata and message as well as paths and file text.
            data = text.encode()
            digest.update(b"S" + len(data).to_bytes(8, "big"))
            digest.update(data)
            searches += 1
            return pattern.search(text)

    def count(*args, **kwargs):
        nonlocal processes
        processes += 1
        return launch(*args, **kwargs)

    def path_check(name):
        nonlocal paths
        paths += 1
        digest.update(b"P" + name.encode() + b"\0")
        return blocked(name)

    def inspect_file(name, data, errors):
        nonlocal files, size
        files += 1
        size += len(data)
        digest.update(b"B" + name.encode() + b"\0" + len(data).to_bytes(8, "big"))
        digest.update(data)
        return inspect(name, data, errors)

    try:
        checks.SENSITIVE = Searches()
        checks.inspect_blob, checks.blocked_path, subprocess.Popen = inspect_file, path_check, count
        start = time.perf_counter_ns()
        if mode == "staged":
            if checks.check(True):
                raise ValueError("Staged check failed")
            commits = 0
        else:
            commits = history.scan([BASE])
        elapsed = round((time.perf_counter_ns() - start) / 1e9, 6)
    finally:
        checks.SENSITIVE = pattern
        checks.inspect_blob, checks.blocked_path, subprocess.Popen = inspect, blocked, launch
    return dict(side=side, mode=mode, seconds=elapsed, processes=processes, commits=commits,
                paths=paths, files=files, bytes=size, searches=searches, order_digest=digest.hexdigest())


def schedule(rounds: int):
    if type(rounds) is not int or not 3 <= rounds <= 10:
        raise ValueError("Use 3 to 10 rounds")
    for i in range(rounds):
        for side in SIDES if i % 2 == 0 else reversed(SIDES):
            for mode in MODES:
                yield side, mode


def process_count(side: str, mode: str) -> int:
    # Count only subprocesses started here, not Git's internal work.
    work = WORK[mode]
    if mode == "staged":
        return 1 + (work["files"] if side == "before" else 1)
    queries = work["commits"] + work["files"] if side == "before" else 1
    return 2 + work["commits"] + queries


def compare(rows: list, rounds: int) -> dict:
    planned = list(schedule(rounds))
    if not isinstance(rows, list) or len(rows) != len(planned):
        raise ValueError("Missing or extra trial")
    result = {}
    for row, (side, mode) in zip(rows, planned):
        if (not isinstance(row, dict) or row.get("side") != side or row.get("mode") != mode
                or type(row.get("seconds")) not in (int, float) or not math.isfinite(row["seconds"])
                or row["seconds"] <= 0 or type(row.get("processes")) is not int or row["processes"] <= 0):
            raise ValueError("Invalid time, process count or run order")
        scope = {k: v for k, v in row.items() if k not in ("side", "mode", "seconds", "processes")}
        if scope != WORK[mode] or any(type(scope[k]) is not type(v) for k, v in WORK[mode].items()):
            raise ValueError("Files, paths, order or commit count changed")
        if row["processes"] != process_count(side, mode):
            raise ValueError("Unexpected Git process count")
    for mode in MODES:
        a, b = ([r["seconds"] for r in rows if (r["side"], r["mode"]) == (s, mode)] for s in SIDES)
        first, second = statistics.median(a), statistics.median(b)
        result[mode] = {"before_s": round(first, 6), "after_s": round(second, 6),
                        "faster_pairs": sum(y < x for x, y in zip(a, b)),
                        "reduction_pct": round((first - second) / first * 100, 2)}
    return result


def snapshot(folder: Path) -> str:
    digest = hashlib.sha256()
    for name in FILES:
        path = folder / name
        if path.is_symlink() or not path.is_file():
            raise ValueError("Missing or linked benchmark input")
        data = path.read_bytes()
        digest.update(name.encode() + b"\0" + len(data).to_bytes(8, "big"))
        digest.update(data)
    return digest.hexdigest()


def verify(items: dict) -> dict:
    fields = {"revision", "tools_sha256", "python", "git", "rounds", "runs", "median"}
    if (not isinstance(items, dict) or set(items) != fields or items["revision"] != BASE
            or any(not isinstance(items[k], str) for k in ("tools_sha256", "python", "git"))
            or not re.fullmatch("[0-9a-f]{64}", items["tools_sha256"])
            or not re.fullmatch(r"3\.\d+\.\d+", items["python"])
            or not re.fullmatch(r"git version [0-9][A-Za-z0-9. ()+-]{1,100}", items["git"])):
        raise ValueError("Unexpected repository check record")
    result = compare(items["runs"], items["rounds"])
    if result != items["median"] or any(
            type(value) is not type(items["median"][mode][key])
            for mode, stats in result.items() for key, value in stats.items()):
        raise ValueError("Mismatched summary")
    return result


def measure(root: Path, rounds: int) -> dict:
    plan = list(schedule(rounds))
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "PYTHON"))}
    env.update(GIT_TERMINAL_PROMPT="0", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL="file")
    with tempfile.TemporaryDirectory(prefix="mote-repository-") as area:
        work = Path(area).resolve() / "snapshot"
        runner = Path(area).resolve() / "tools"
        work.mkdir()
        runner.mkdir()
        expected = snapshot(TOOLS)
        for name in FILES:
            (runner / name).write_bytes((TOOLS / name).read_bytes())

        def run(*args):
            return subprocess.run(args, cwd=work, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                  env=env, check=True, timeout=600, text=True, encoding="utf-8").stdout.strip()

        def clean():
            if snapshot(runner) != expected:
                raise ValueError("Benchmark tools changed")
            if run("git", "rev-parse", "HEAD") != BASE or run("git", "status", "--porcelain"):
                raise ValueError("Benchmark checkout changed")

        run("git", "init", "--quiet", "--template=")
        run("git", "fetch", "--quiet", "--no-tags", "--no-recurse-submodules", str(root.resolve()), BASE)
        run("git", "checkout", "--quiet", "--detach", BASE)
        if run("git", "rev-parse", "--is-shallow-repository") != "false":
            raise ValueError("Need the complete local history")
        results = []
        for side, mode in plan:
            clean()
            line = run(sys.executable, "-I", "-B", "-X", "utf8", "-c", SAMPLE, str(runner), side, mode)
            row = json.loads(line)
            clean()
            results.append(row)
            print(side, mode, row["seconds"], file=sys.stderr, flush=True)
        return {"revision": BASE, "tools_sha256": expected, "python": sys.version.split()[0], "git": run("git", "--version"),
                "rounds": rounds, "runs": results, "median": compare(results, rounds)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    flag = parser.add_mutually_exclusive_group(required=True)
    flag.add_argument("--rounds", type=int)
    flag.add_argument("--verify", type=Path)
    args = parser.parse_args()
    try:
        if args.verify:
            from build_report import unique
            data = verify(json.loads(args.verify.read_text(encoding="utf-8"), object_pairs_hook=unique))
        else:
            data = measure(TOOLS.parent, args.rounds)
            verify(data)
        print(json.dumps(data, indent=2, sort_keys=True))
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        print(f"STOP: {error}", file=sys.stderr)
        sys.exit(1)
