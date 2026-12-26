"""Validate and compare MoteShift build timing JSONL without running any builds."""

from __future__ import annotations

import argparse
import hashlib
from collections import Counter
import json
import math
import re
from pathlib import Path
import statistics
import sys

if __package__:
    from .build_bench import MODES, default_modes
else:
    from build_bench import MODES, default_modes

CONDITIONS = ("schema", "revision", "lock", "rustc", "cargo", "host", "os", "jobs", "registry")
STEPS = ("clean", "noop", "edit_core", "edit_desktop", "tests", "tests_warm",
         "core_tests_warm", "check", "check_warm")
TESTS = ("tests", "tests_warm", "core_tests_warm")
PACKAGES = {"moteshift", "moteshift-core", "moteshift-platform", "moteshift-desktop"}
# These two edits have deliberately different dependency graphs. Reusing any
# local test binary for the first test build would change the workload.
REBUILDS = {"edit_core": PACKAGES - {"moteshift-platform"},
            "edit_desktop": {"moteshift-desktop"}, "tests": PACKAGES}


def settings(record: dict, schema: int) -> tuple:
    if (type(record["schema"]) is not int or record["schema"] != schema
            or type(record["jobs"]) is not int or not 1 <= record["jobs"] <= 8
            or type(record["round"]) is not int or type(record["binary_bytes"]) is not int
            or record["binary_bytes"] <= 0 or record["registry"] != "preloaded-offline"):
        raise ValueError("invalid schema, job settings, round, registry or binary size")
    fields = tuple(record[k] for k in CONDITIONS)
    if schema in (3, 4, 5):
        node, deployment = record["node"], record["deployment"]
        if not re.fullmatch(r"v\d+\.\d+\.\d+|not-required", node) or not re.fullmatch(
                r"\d+(?:\.\d+){0,2}|default", deployment):
            raise ValueError("invalid runtime conditions")
        if schema in (4, 5):
            machine = record.get("machine")
            if (not isinstance(machine, str) or not re.fullmatch("[a-z0-9_]+", machine)
                    or record["os"] not in ("Windows", "Darwin")
                    or record["variant"] not in default_modes(record["os"], machine)):
                raise ValueError("invalid platform or mode")
            return (*fields, node, deployment, machine)
        return (*fields, node, deployment)
    return fields


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def load(paths: list[Path]) -> list[dict]:
    return [json.loads(row, object_pairs_hook=unique) for path in paths
            for row in path.read_text(encoding="utf-8").splitlines() if row.strip()]


def exhaustive(records: list[dict], required: tuple[str, ...], rounds: int) -> None:
    if not records or len(set(required)) != len(required) or "stock" not in required or rounds < 3:
        raise ValueError("require stock, distinct variants and at least three rounds")
    if set(required) - set(MODES):
        raise ValueError("unknown variant")
    expected = Counter((mode, index) for mode in required for index in range(1, rounds + 1))
    actual = Counter()
    schema = records[0]["schema"]
    if schema not in (1, 3, 4):
        raise ValueError("unexpected benchmark schema")
    conditions = settings(records[0], schema)
    counts = {}
    manifests = {}
    full_builds = set()
    checked = {}
    for record in records:
        if settings(record, schema) != conditions:
            raise ValueError("workspace, lockfile, host, toolchain or job settings differ")
        actual[(record["variant"], record["round"])] += 1
        steps = record["steps"]
        if set(steps) != set(STEPS):
            raise ValueError("incomplete workload")
        for step, sample in steps.items():
            time = sample["seconds"]
            if type(time) not in (int, float) or not math.isfinite(time) or time <= 0:
                raise ValueError("invalid elapsed time")
            if type(sample["compiled"]) is not int or sample["compiled"] < 0:
                raise ValueError("invalid compilation count")
            members = sample["workspace"]
            if (not isinstance(members, list) or not all(isinstance(m, str) for m in members)
                    or len(members) != len(set(members)) or len(members) > sample["compiled"]
                    or not set(members) <= PACKAGES or (step == "clean" and set(members) != PACKAGES)
                    or (step in ("noop", "tests_warm", "core_tests_warm", "check_warm") and sample["compiled"])):
                raise ValueError("compiled package count or warm-state mismatch")
            if schema in (3, 4):
                if step == "clean":
                    full_builds.add(sample["compiled"])
                    if sample["compiled"] <= len(PACKAGES) or len(full_builds) != 1:
                        raise ValueError("different or incomplete clean builds")
                elif step in REBUILDS:
                    expected_members = REBUILDS[step]
                    if set(members) != expected_members or sample["compiled"] != len(expected_members):
                        raise ValueError("different edit or test build workload")
            if schema == 4 and step in ("check", "check_warm"):
                count = sample.get("checked")
                packages = sample.get("checked_workspace")
                identity = sample.get("check_set")
                if (type(count) is not int or count < 0 or not isinstance(packages, list)
                        or not isinstance(identity, str) or not re.fullmatch("[a-f0-9]{64}", identity)):
                    raise ValueError("invalid checked-package observations")
                empty = hashlib.sha256(b"[]").hexdigest()
                if step == "check":
                    # Cargo can compile the native package's build script instead of
                    # listing it as Checking. Both roles count towards local coverage.
                    # Different profiles can reuse different dependency artifacts.
                    if (not all(isinstance(name, str) for name in packages) or not packages
                            or packages != sorted(set(packages)) or set(packages) | set(members) != PACKAGES
                            or count < len(packages) or identity == empty):
                        raise ValueError("incomplete local check workload")
                    observed = (count, identity, tuple(packages), sample["compiled"], tuple(sorted(members)))
                    if checked.setdefault(record["variant"], observed) != observed:
                        raise ValueError("different check work within one profile")
                elif count or packages or identity != empty:
                    raise ValueError("warm check repeated work")
            if step in TESTS:
                keys = sample["passed"], sample["ignored"]
                if (not all(type(n) is int and n >= 0 for n in keys)
                        or not keys[0] or keys != counts.setdefault(step, keys)):
                    raise ValueError("test workload differs")
                if schema in (3, 4):
                    digest = sample["test_set"]
                    group = "core" if step == "core_tests_warm" else "workspace"
                    if not re.fullmatch("[0-9a-f]{64}", digest) or manifests.setdefault(group, digest) != digest:
                        raise ValueError("test names or ignored status differ")
        if counts["tests"] != counts["tests_warm"]:
            raise ValueError("different workspace test counts")
        if (steps["noop"]["compiled"] or not steps["clean"]["compiled"]
                or "moteshift-core" not in steps["edit_core"]["workspace"]
                or "moteshift-desktop" not in steps["edit_desktop"]["workspace"]):
            raise ValueError("unexpected rebuild")
    if actual != expected:
        raise ValueError("missing, extra or repeated variant/round pair")


def compare(records: list[dict], modes: tuple[str, ...], rounds: int) -> dict:
    exhaustive(records, modes, rounds)
    groups = {k: [row for row in records if row["variant"] == k] for k in modes}
    data = {}
    for step in STEPS:
        # Time pairs by their round number. A faster median alone can hide
        # individual regressions, especially for millisecond warm rebuilds.
        reference = {r["round"]: r["steps"][step]["seconds"] for r in groups["stock"]}
        baseline = statistics.median(reference.values())
        data[step] = {}
        for mode, group in groups.items():
            samples = [row["steps"][step]["seconds"] for row in group]
            median = statistics.median(samples)
            faster = sum(r["steps"][step]["seconds"] < reference[r["round"]] for r in group)
            data[step][mode] = {"median_s": round(median, 5), "min_s": min(samples), "max_s": max(samples),
                                "reduction_pct": round(100 * (baseline - median) / baseline, 2),
                                "faster_rounds": faster}
    result = {"rounds": rounds, "tests": {k: records[0]["steps"][k]["passed"] for k in TESTS},
              "steps": data, "median_binary_bytes": {
                  k: statistics.median(r["binary_bytes"] for r in group) for k, group in groups.items()}}
    if records[0]["schema"] == 4:
        fields = ("compiled", "workspace", "checked", "checked_workspace", "check_set")
        result["first_check"] = {mode: {k: group[0]["steps"]["check"][k] for k in fields}
                                 for mode, group in groups.items()}
    return result


def cache_comparison(records: list[dict], rounds: int) -> dict:
    if not records or rounds < 3 or len(records) != rounds:
        raise ValueError("require at least three paired measurements")
    schema = records[0]["schema"]
    if schema not in (2, 5):
        raise ValueError("unexpected cache schema")
    conditions = settings(records[0], schema)
    clean_count = records[0]["steps"]["clean"]["compiled"]
    if {row["round"] for row in records} != set(range(1, rounds + 1)):
        raise ValueError("unexpected cache experiment rounds")
    data = {"clean": [], "warm_dependencies": []}
    for row in records:
        if (settings(row, schema) != conditions or row["variant"] != "stock"
                or set(row["steps"]) != set(data) or row["steps"]["clean"]["compiled"] != clean_count):
            raise ValueError("cache workload differs")
        for step, values in data.items():
            sample = row["steps"][step]
            wall = sample["seconds"]
            if (type(wall) not in (float, int) or not math.isfinite(wall) or wall <= 0
                    or not isinstance(sample["workspace"], list) or len(sample["workspace"]) != len(PACKAGES)
                    or set(sample["workspace"]) != PACKAGES or type(sample["compiled"]) is not int
                    or sample["compiled"] < len(PACKAGES)
                    or (step == "clean") != (sample["compiled"] > len(PACKAGES))):
                raise ValueError("cache workload did not rebuild the four local packages")
            values.append(wall)
    before, after = (statistics.median(data[k]) for k in ("clean", "warm_dependencies"))
    faster = sum(warm < clean for clean, warm in zip(data["clean"], data["warm_dependencies"]))
    return {"rounds": rounds, "clean_median_s": before, "warm_dependencies_median_s": after,
            "reduction_pct": round(100 * (before - after) / before, 2), "faster_rounds": faster}


def main() -> int:
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("files", nargs="+", type=Path)
    args.add_argument("--rounds", type=int, default=4)
    args.add_argument("--dependencies", action="store_true", help="Check paired stock dependency-cache measurements")
    args.add_argument("--modes", nargs="+", choices=MODES)
    params = args.parse_args()
    if params.dependencies and params.modes and params.modes != ["stock"]:
        args.error("The paired cache comparison uses stock only.")
    try:
        records = load(params.files)
        if not records:
            raise ValueError("empty results")
        if params.modes is None:
            first = records[0]
            system = first["os"]
            arch = first.get("machine", str(first["host"]).split("-")[0])
            if not isinstance(arch, str):
                raise ValueError("missing architecture")
            params.modes = ("stock",) if params.dependencies else default_modes(system, arch)
        result = (cache_comparison(records, params.rounds) if params.dependencies
                  else compare(records, tuple(params.modes), params.rounds))
        print(json.dumps(result, sort_keys=True, indent=2))
        return 0
    except (OSError, KeyError, ValueError, TypeError, OverflowError) as error:
        print(f"Cannot compare samples: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
