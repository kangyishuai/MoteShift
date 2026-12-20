"""Time a trusted, committed MoteShift tree. Never run Cargo in the working tree.

Before running, prime the package registry with cargo fetch --locked. Only the
registry is copied. Credentials, Git settings and private files are not staged.
Print one sanitized JSON record per completed round. See the build speed notes.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import time

if __package__:
    from .dev_env import workspace_environment
else:
    from dev_env import workspace_environment

ROOT = Path(__file__).resolve().parents[1]
MODES = ("stock", "deps", "line", "none", "nonincremental", "lld")
CORE = Path("crates/moteshift-core/src/draft.rs")
HOST = Path("apps/desktop/src/desktop.rs")
INPUTS = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates", "apps", "platform"]
EDITOR = "crates/moteshift/tests/editor.rs"
BRIDGE = "tests/vscode"
TEST_NAME = re.compile(r"^test (.+?) \.\.\. (ok|ignored)(?:, [^\n]*)?$", re.M)
TEST_RESULT = re.compile(
    r"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; (\d+) measured; (\d+) filtered out", re.M)


def fetch(command: list[str], cwd: Path, env: dict | None = None) -> str:
    return subprocess.check_output(command, cwd=cwd, env=env, text=True, encoding="utf-8",
                                   errors="replace", timeout=120).strip()


def revision(repo: Path, value: str) -> str:
    if value != "HEAD" and not re.fullmatch("[0-9a-f]{40}", value):
        raise ValueError("Use HEAD or the full hash of a trusted local commit.")
    return fetch(["git", "rev-parse", "--verify", value + "^{commit}"], repo)


def checkout(repo: Path, commit: str, scratch: Path) -> Path:
    """Materialize tracked, regular build inputs only. Reject links and traversal."""
    packet = scratch / "tree.tar"
    # The editor integration test starts the checked-in synthetic Node
    # receiver. Older benchmark revisions predate that directory.
    extras = [BRIDGE] if fetch(["git", "ls-tree", "--name-only", commit, "--", EDITOR], repo) else []
    subprocess.run(["git", "archive", "--format=tar", "-o", str(packet), commit, "--", *INPUTS, *extras],
                   cwd=repo, check=True, timeout=180)
    base = scratch / "source"
    base.mkdir()
    with tarfile.open(packet, "r:") as tar:
        for member in tar:
            out = (base / member.name).resolve()
            if not out.is_relative_to(base) or not (member.isdir() or member.isfile()):
                raise ValueError("Unexpected input type in benchmark source.")
            if member.isdir():
                out.mkdir(parents=True, exist_ok=True)
            else:
                out.parent.mkdir(parents=True, exist_ok=True)
                with tar.extractfile(member) as src, out.open("xb") as dest:
                    shutil.copyfileobj(src, dest)
    if extras:
        needed = (EDITOR, f"{BRIDGE}/bridge.js", f"{BRIDGE}/host.js", "apps/vscode/controller.js")
        if not all((base / item).is_file() for item in needed):
            raise ValueError("Editor benchmark inputs are incomplete.")
    return base


def change(file: Path, before: str, after: str) -> None:
    raw = file.read_bytes()
    if raw.count(before.encode()) != 1:
        raise ValueError("Edit site changed. Define a new workload and repeat all variants.")
    file.write_bytes(raw.replace(before.encode(), after.encode()))


def config(mode: str, env: dict, source: Path) -> list[str]:
    if mode not in MODES:
        raise ValueError("Unknown variant")
    args = []
    if mode in ("deps", "line", "none"):
        for profile in ("dev", "test"):
            args += ["--config", f'profile.{profile}.package."*".debug=0']
            if mode != "deps":
                level = '"line-tables-only"' if mode == "line" else "0"
                args += ["--config", f"profile.{profile}.debug={level}"]
    if mode == "nonincremental":
        env["CARGO_INCREMENTAL"] = "0"
    if mode == "lld":
        host = fetch(["rustc", "-vV"], source, env).split("host: ")[1].splitlines()[0]
        if host != "aarch64-apple-darwin":
            raise ValueError("The ld64.lld experiment here targets Apple Silicon only.")
        root = Path(fetch(["rustc", "--print", "sysroot"], source, env))
        linker = root / "lib/rustlib" / host / "bin/gcc-ld/ld64.lld"
        if not linker.is_file():
            raise ValueError("Rust-provided ld64.lld unavailable")
        env["CARGO_ENCODED_RUSTFLAGS"] = "-Clink-arg=-fuse-ld=" + str(linker)
    return args


def copy_registry(repo: Path, cargo: Path) -> None:
    """Copy regular local package files into a new, isolated Cargo home."""
    base = workspace_environment(repo)
    registry = Path(base.get("CARGO_HOME", str(Path.home() / ".cargo"))) / "registry"
    if not registry.is_dir():
        raise ValueError("Missing local Cargo registry. Prime it before measuring.")
    if cargo.exists() or cargo.is_symlink():
        raise ValueError("Use a fresh temporary Cargo home")

    def ordinary(source: Path) -> os.stat_result:
        info = source.lstat()
        if (stat.S_ISLNK(info.st_mode) or
                getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
            raise ValueError("Package cache links and junctions are not supported")
        return info

    def copy(source: Path, dest: Path) -> None:
        info = ordinary(source)
        if stat.S_ISDIR(info.st_mode):
            dest.mkdir(parents=True)
            for child in source.iterdir():
                copy(child, dest / child.name)
        elif stat.S_ISREG(info.st_mode):
            shutil.copy2(source, dest, follow_symlinks=False)
            if dest.is_symlink():
                raise ValueError("Package cache entry changed while copying")
        else:
            raise ValueError("Expected only regular files and directories in the package cache")

    ordinary(registry)
    for part in ("index", "cache", "src"):
        copy(registry / part, cargo / "registry" / part)


def environment(cargo: Path, target: Path, jobs: int, repo: Path = ROOT) -> dict:
    if not 1 <= jobs <= 8:
        raise ValueError("Use 1 to 8 workers")
    env = {k: v for k, v in workspace_environment(repo).items() if not k.startswith(
        ("CARGO_", "RUSTC_", "RUSTFLAGS", "RUSTDOCFLAGS", "RUSTUP_TOOLCHAIN", "RUST_TEST_", "RAYON_")
    ) and k not in ("RUSTC", "RUSTDOC", "CFLAGS", "CXXFLAGS", "LDFLAGS", "NODE_OPTIONS", "NODE_PATH", "MOTESHIFT_BUILD_SOURCE")}
    env.update(CARGO_BUILD_JOBS=str(jobs), CARGO_HOME=str(cargo), CARGO_TARGET_DIR=str(target),
               CARGO_NET_OFFLINE="true", CARGO_TERM_COLOR="never", RUST_TEST_THREADS=str(jobs),
               RAYON_NUM_THREADS=str(jobs))
    return env


def test_summary(output: str) -> dict:
    groups = TEST_RESULT.findall(output)
    if any(int(m) or int(f) for _, _, m, f in groups) or len(groups) != output.count("test result:"):
        raise ValueError("Filtered, measured or unrecognized Rust test suite.")
    passed = sum(int(n) for n, *_ in groups)
    ignored = sum(int(n) for _, n, *_ in groups)
    rows = TEST_NAME.findall(output)
    if not passed or sum(state == "ok" for _, state in rows) != passed or len(rows) != passed + ignored:
        raise ValueError("Missing or inconsistent Rust test names.")
    # Preserve multiplicities and ignored status, independent of test order.
    names = json.dumps(sorted(rows), ensure_ascii=True, separators=(",", ":")).encode("ascii")
    return {"passed": passed, "ignored": ignored, "test_set": hashlib.sha256(names).hexdigest()}


def timed(source: Path, env: dict, flags: list[str], action: str, scope: list[str], stage: str) -> dict:
    command = ["cargo", *flags, action, "--locked", "--offline", *scope]
    begin = time.perf_counter_ns()
    result = subprocess.run(command, cwd=source, env=env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            text=True, encoding="utf-8", errors="replace", timeout=2400)
    seconds = round((time.perf_counter_ns() - begin) / 1e9, 5)
    if result.returncode:
        # Keep diagnostics local. Do not include raw Cargo logs in published results.
        print("\n".join(result.stdout.splitlines()[-15:]), file=sys.stderr)
        raise ValueError(f"{stage} failed. Exclude the incomplete round.")
    compiled = re.findall(r"^\s*Compiling ([\w-]+) v", result.stdout, re.M)
    data = {"seconds": seconds, "compiled": len(compiled),
            "workspace": sorted({name for name in compiled if name.startswith("moteshift")})}
    if action == "check":
        checks = sorted(re.findall(r"^\s*Checking ([\w-]+) v(\S+)", result.stdout, re.M))
        manifest = json.dumps(checks, separators=(",", ":")).encode("ascii")
        data.update(checked=len(checks), check_set=hashlib.sha256(manifest).hexdigest(),
                    checked_workspace=sorted({n for n, _ in checks if n.startswith("moteshift")}))
    if action == "test":
        data.update(test_summary(result.stdout))
    print(f"{stage} {seconds:.3f}s", file=sys.stderr, flush=True)
    return data


def clear_local_members(work: Path, source: Path, target: Path, env: dict, flags: list[str]) -> None:
    """Remove only this experiment's own four packages. Keep all dependencies."""
    if (target != work / "build" or source != work / "source" or target.is_symlink()
            or source.is_symlink() or work.resolve().parent != Path(tempfile.gettempdir()).resolve()
            or not work.name.startswith("mote-build-") or env["CARGO_TARGET_DIR"] != str(target)
            or work.resolve().is_relative_to(ROOT.resolve())):
        raise ValueError("Refusing to clear an unowned build directory")
    subprocess.run(["cargo", *flags, "clean", "--locked", "--offline", "--target-dir", str(target),
                    "-p", "moteshift", "-p", "moteshift-core", "-p", "moteshift-platform",
                    "-p", "moteshift-desktop"], cwd=source, env=env, check=True, timeout=180,
                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def one(repo: Path, commit: str, variant: str, run: int, jobs: int, dependencies: bool = False) -> dict:
    if platform.system() not in ("Darwin", "Windows"):
        raise ValueError("This desktop workload requires a native Mac or Windows checkout")
    with tempfile.TemporaryDirectory(prefix="mote-build-") as tmp:
        work = Path(tmp).resolve()
        source = checkout(repo, commit, work)
        if re.search(r"^\s*\[profile\.(?:dev|test)[.\]]", (source / "Cargo.toml").read_text(encoding="utf-8"), re.M):
            raise ValueError("Use the documented pre-optimization revision with no dev/test overrides")
        cargo, target = work / "cargo", work / "build"
        env = environment(cargo, target, jobs, repo)
        copy_registry(repo, cargo)
        flags = config(variant, env, source)
        compiler = fetch(["rustc", "-vV"], source, env)
        rust = compiler.splitlines()[0]
        triple = compiler.split("host: ")[1].splitlines()[0]
        rec = {"schema": 4, "revision": commit, "variant": variant, "round": run,
               "rustc": rust, "cargo": fetch(["cargo", "-V"], source, env), "host": triple,
               "os": platform.system(), "jobs": jobs, "registry": "preloaded-offline",
               "lock": hashlib.sha256((source / "Cargo.lock").read_bytes()).hexdigest()}
        uses_node = not dependencies and (source / EDITOR).is_file()
        node = fetch(["node", "--version"], source, env) if uses_node else "not-required"
        deployment = env.get("MACOSX_DEPLOYMENT_TARGET", "default")
        if not re.fullmatch(r"v\d+\.\d+\.\d+|not-required", node) or not re.fullmatch(
                r"\d+(?:\.\d+){0,2}|default", deployment):
            raise ValueError("Unexpected build environment")
        rec.update(node=node, deployment=deployment, machine=platform.machine().lower())
        print(f"round {run} {variant} {commit[:12]} {triple} jobs={jobs}", file=sys.stderr, flush=True)
        times = {}

        def step(name: str, action: str = "build", packages: tuple[str, ...] = ("--workspace",)) -> None:
            times[name] = timed(source, env, flags, action, list(packages), name)

        step("clean")
        exe = target / "debug" / ("moteshift-desktop.exe" if os.name == "nt" else "moteshift-desktop")
        rec["binary_bytes"] = exe.stat().st_size
        if dependencies:
            clear_local_members(work, source, target, env, flags)
            step("warm_dependencies")
            warm = times["warm_dependencies"]
            if warm["compiled"] != 4 or warm["workspace"] != times["clean"]["workspace"] or len(warm["workspace"]) != 4:
                raise ValueError("Unexpected build with cached dependencies")
            rec.update(schema=5, steps=times)
            return rec
        step("noop")
        change(source / CORE, "    pub fn contains(&self, id: BatchId)",
               "    #[inline(never)]\n    pub fn contains(&self, id: BatchId)")
        step("edit_core")
        change(source / HOST, '.with_title("轻遥  ·  MoteShift")', '.with_title("轻遥  ·  MoteShift · Dev")')
        step("edit_desktop")
        for name in ("tests", "tests_warm"):
            step(name, "test")
        step("core_tests_warm", "test", ("-p", "moteshift-core"))
        step("check", "check", ("--workspace", "--all-targets"))
        step("check_warm", "check", ("--workspace", "--all-targets"))
        if times["noop"]["compiled"] or not all(times[k]["compiled"] for k in ("clean", "edit_core", "edit_desktop")):
            raise ValueError("Rebuild workload was not observed")
        if ("moteshift-core" not in times["edit_core"]["workspace"]
                or "moteshift-desktop" not in times["edit_desktop"]["workspace"]):
            raise ValueError("Expected modified package was not rebuilt")
        if any(times["tests"][key] != times["tests_warm"][key] for key in ("passed", "ignored", "test_set")):
            raise ValueError("Inconsistent test count")
        rec["steps"] = times
        return rec


def default_modes(system: str, machine: str) -> tuple[str, ...]:
    apple_arm = system == "Darwin" and machine.lower() in ("arm64", "aarch64")
    return tuple(mode for mode in MODES if mode != "lld" or apple_arm)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", default="b4962b73288b629393d5eaec23884f5a57c6731a", help="trusted source commit")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--dependencies", action="store_true",
                        help="Compare a clean target with dependency-only reuse inside a new temporary directory")
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--first", type=int, default=1)
    parser.add_argument("--modes", nargs="+", choices=MODES)
    args = parser.parse_args()
    supported = default_modes(platform.system(), platform.machine())
    if args.modes is None:
        args.modes = ["stock"] if args.dependencies else list(supported)
    if "lld" in args.modes and "lld" not in supported:
        parser.error("The ld64.lld experiment here targets Apple Silicon only.")
    if args.dependencies and args.modes != ["stock"]:
        parser.error("The paired cache experiment uses stock only.")
    if not (1 <= args.rounds <= 10 and args.first >= 1 and len(set(args.modes)) == len(args.modes)):
        parser.error("Use 1 to 10 rounds and distinct variants")
    commit = revision(ROOT, args.revision)
    for i in range(args.first, args.first + args.rounds):
        modes = args.modes if i % 2 else reversed(args.modes)
        for name in modes:
            print(json.dumps(one(ROOT, commit, name, i, args.jobs, args.dependencies), sort_keys=True), flush=True)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Benchmark stopped: {error}", file=sys.stderr)
        sys.exit(1)
