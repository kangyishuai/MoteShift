"""Compare local feedback loops in a disposable, trusted checkout. No release."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile
import time

if __package__:
    from . import build_bench as bench
    from .build_report import unique
else:
    import build_bench as bench
    from build_report import unique

ROOT = Path(__file__).resolve().parents[1]


def order(index: int) -> tuple[str, str]:
    return ("check", "fast") if index % 2 else ("fast", "check")


def number(pattern: str, output: str) -> int:
    matches = re.findall(pattern, output, re.M)
    if len(matches) != 1 or int(matches[0]) < 1:
        raise ValueError("missing or duplicate test summary")
    return int(matches[0])


def scope(mode: str, output: str, system: str) -> dict:
    """Check the exact command sequence, end marker and test workload."""
    lines = output.rstrip().splitlines()
    finish = f"OK: {mode}. No hardware test or release performed."
    if (mode not in ("fast", "check") or not lines or lines[-1] != finish
            or lines.count(finish) != 1):
        raise ValueError("unfinished or duplicate gate")
    commands = ["+ cargo fmt --all -- --check"]
    stats = bench.test_summary(output)
    if mode == "fast":
        commands += ["+ cargo check --workspace --all-targets --all-features --locked --offline",
                     "+ cargo test --locked --offline -p moteshift-core"]
    else:
        verify = "OK: scope, evidence links, scenarios, contracts, repository hygiene and CI references"
        archive = "Verified eight local VSIX entries. No installation or publication."
        if lines[0] != verify or lines.count(verify) != 1 or lines.count(archive) != 1:
            raise ValueError("incomplete repository or archive verification")
        commands[:0] = ["+ python -B -m unittest discover -s tests -v",
                        "+ python -B tools/build_editor.py --verify-only"]
        commands += ["+ cargo clippy --workspace --all-targets --all-features --locked -- -D warnings",
                     "+ cargo test --workspace --all-features --locked",
                     "+ cargo test --example m0-replay --locked"]
        platform_probe = {"darwin": "mac", "win32": "windows"}.get(system)
        if platform_probe:
            commands.extend("+ cargo run --locked --offline -p moteshift-desktop -- " + option
                            for option in ("--native-test", "--self-test", "--resident-test"))
        commands.append("+ cargo doc --workspace --all-features --locked --no-deps")
        if platform_probe:
            commands.append(f"+ python -B tools/{platform_probe}_probe.py self-test")
        stats["desktop_checks"] = bool(platform_probe)
        summaries = re.findall(r"^Ran (\d+) tests? in \d+(?:\.\d+)?s\n\nOK(?: \(skipped=(\d+)\))?$",
                               output, re.M)
        if len(summaries) != 1:
            raise ValueError("missing or duplicate Python test result")
        total, skipped = summaries[0]
        stats["python_tests"], stats["python_skipped"] = int(total), int(skipped or 0)
        if stats["python_tests"] <= stats["python_skipped"]:
            raise ValueError("no passing Python tests")
        stats["node_tests"] = number(r"^(?:ℹ|#) tests ([0-9]+)\s*$", output)
        if stats["node_tests"] != number(r"^(?:ℹ|#) pass ([0-9]+)\s*$", output):
            raise ValueError("editor tests were skipped")
        stats["cases"] = number(r"^M0: ([0-9]+) synthetic cases x 1000,", output)
    actual = [re.sub(r"^\+ .+? -B ", "+ python -B ", line) for line in lines if line.startswith("+ ")]
    if actual != commands:
        raise ValueError("missing, unexpected or reordered command")
    return stats


def summarize(samples: dict, rounds: int) -> dict:
    if (type(rounds) is not int or not 3 <= rounds <= 10
            or not isinstance(samples, dict) or set(samples) != {"fast", "check"}):
        raise ValueError("expected two distinct feedback workloads")
    medians = {}
    for mode, times in samples.items():
        if (not isinstance(times, list) or len(times) != rounds
                or any(type(x) not in (int, float) or not math.isfinite(x) or x <= 0 for x in times)):
            raise ValueError("missing or invalid feedback timings")
        medians[mode] = round(statistics.median(times), 5)
    return medians


def verify_report(record: dict) -> dict:
    """Recompute separate waits from the sanitized record. Never infer a compiler speedup."""
    if not isinstance(record, dict) or type(record.get("schema")) is not int or record["schema"] != 1:
        raise ValueError("unknown feedback record")
    medians = summarize(record["elapsed_s"], record["rounds"])
    if (record["median_s"] != medians or not isinstance(record["warmup_s"], dict)
            or set(record["warmup_s"]) != set(medians)
            or set(record["scope"]) != set(medians)
            or type(record["jobs"]) is not int or not 1 <= record["jobs"] <= 8
            or record["registry"] != "preloaded-offline"
            or not re.fullmatch("[0-9a-f]{40}", record["revision"])
            or not re.fullmatch("[0-9a-f]{64}", record["lock"])):
        raise ValueError("inconsistent feedback record")
    for mode, elapsed in record["warmup_s"].items():
        if type(elapsed) not in (int, float) or not math.isfinite(elapsed) or elapsed <= 0:
            raise ValueError("missing or invalid warmup")
        entry = record["scope"][mode]
        counters = {"passed", "ignored"}
        if mode == "check":
            counters.update(("python_tests", "python_skipped", "node_tests", "cases"))
        keys = counters | {"test_set"} | ({"desktop_checks"} if mode == "check" else set())
        if (set(entry) != keys or not re.fullmatch("[0-9a-f]{64}", entry["test_set"])
                or any(type(entry[k]) is not int or entry[k] < (0 if k in {"ignored", "python_skipped"} else 1)
                       for k in counters)):
            raise ValueError("invalid feedback test summary")
    full = record["scope"]["check"]
    if (full["desktop_checks"] is not (record["os"] in ("Darwin", "Windows"))
            or full["python_tests"] <= full["python_skipped"]):
        raise ValueError("inconsistent platform coverage")
    return medians


def checked_tree(root: Path, commit: str, env: dict) -> None:
    if (bench.fetch(["git", "rev-parse", "HEAD"], root, env) != commit
            or bench.fetch(["git", "status", "--porcelain"], root, env)):
        raise ValueError("different or modified benchmark checkout")


def measure(repo: Path, commit: str, jobs: int, rounds: int) -> dict:
    if not 3 <= rounds <= 10 or not re.fullmatch("[a-f0-9]{40}", commit):
        raise ValueError("provide a full local revision and 3 to 10 rounds")
    with tempfile.TemporaryDirectory(prefix="mote-feedback-") as temp:
        work = Path(temp).resolve()
        source, cargo = work / "checkout", work / "cargo"
        source.mkdir()
        env = {k: v for k, v in bench.environment(cargo, work / "build", jobs, repo).items()
               if not k.startswith("GIT_") and k != "MOTESHIFT_BUILD_SOURCE"}
        env.update(PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1", NO_COLOR="1")
        if sys.platform == "darwin":
            env["MACOSX_DEPLOYMENT_TARGET"] = "14.0"
        # The full development check needs a real index, unlike the compiler-only workload.
        # Fetch only the specified local commit, without copying an existing .git directory.
        for cmd in [["git", "init", "-q"],
                    ["git", "fetch", "-q", "--no-tags", "--depth=1", "--no-recurse-submodules",
                     str(repo.resolve()), commit],
                    ["git", "checkout", "--quiet", "--detach", commit]]:
            bench.fetch(cmd, source, env)
        checked_tree(source, commit, env)
        lock = hashlib.sha256((source / "Cargo.lock").read_bytes()).hexdigest()
        bench.copy_registry(repo, cargo)
        results = {"fast": [], "check": []}
        scopes, warm = {}, {}
        for index in range(rounds + 1):
            for mode in order(index):
                checked_tree(source, commit, env)
                start = time.perf_counter_ns()
                done = subprocess.run([sys.executable, "-B", "tools/dev.py", mode], cwd=source, env=env,
                                      stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                      text=True, encoding="utf-8", errors="replace", timeout=2400)
                elapsed = round((time.perf_counter_ns() - start) / 1e9, 5)
                done.check_returncode()
                counts = scope(mode, done.stdout, sys.platform)
                if counts != scopes.setdefault(mode, counts) or elapsed <= 0:
                    raise ValueError("test workload changed or invalid time")
                if index:
                    results[mode].append(elapsed)
                else:
                    warm[mode] = elapsed
                print(f"{index} {mode} {elapsed:.3f}s", file=sys.stderr, flush=True)
        checked_tree(source, commit, env)
        compiler = bench.fetch(["rustc", "-vV"], source, env)
        host = re.search(r"^host: ([a-zA-Z0-9_.-]+)$", compiler, re.M)
        if not host:
            raise ValueError("missing Rust host")
        return {"schema": 1, "revision": commit, "jobs": jobs, "rounds": rounds,
                "host": host[1], "os": platform.system(), "registry": "preloaded-offline",
                "lock": lock, "machine": platform.machine().lower(),
                "deployment": env.get("MACOSX_DEPLOYMENT_TARGET", "default"),
                "python": platform.python_version(), "node": bench.fetch(["node", "--version"], source, env),
                "rustc": compiler.splitlines()[0],
                "cargo": bench.fetch(["cargo", "--version"], source, env),
                "scope": scopes, "warmup_s": warm, "elapsed_s": results,
                "median_s": summarize(results, rounds)}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--revision", help="HEAD or a trusted local commit")
    choice.add_argument("--verify", type=Path, help="recompute a saved report without starting a build")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--rounds", type=int, default=4)
    args = parser.parse_args()
    if args.verify is not None:
        record = json.loads(args.verify.read_text(encoding="utf-8"), object_pairs_hook=unique)
        print(json.dumps(verify_report(record), sort_keys=True))
        return
    report = measure(ROOT, bench.revision(ROOT, args.revision), args.jobs, args.rounds)
    verify_report(report)
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, TypeError, OverflowError, subprocess.SubprocessError) as exc:
        sys.exit(f"Feedback measurement stopped: {exc}")
