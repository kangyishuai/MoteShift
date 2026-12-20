"""Project entry point. Python standard library, no installers or global mutations."""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

import history
import project_checks
import release
import replay

ROOT = Path(__file__).resolve().parents[1]


def environment() -> dict[str, str]:
    env = dict(os.environ)
    env.update(PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1")
    env.setdefault("CARGO_BUILD_JOBS", "2")
    local = ROOT / "local" / "tools"
    # This machine may use an isolated rustup installation. CI only trusts its runner.
    if not env.get("CI") and (local / "rustup" / "toolchains").is_dir():
        env.update(CARGO_HOME=str(local / "cargo"), RUSTUP_HOME=str(local / "rustup"))
        bin_dir = str(local / "cargo" / "bin")
        if env["PATH"].split(os.pathsep, 1)[0] != bin_dir:
            env["PATH"] = os.pathsep.join([bin_dir, env["PATH"]])
    return env


def run(*args: str, extra: dict | None = None) -> None:
    print("+", *args, flush=True)
    env = environment()
    if extra:
        env.update(extra)
    subprocess.run(args, check=True, cwd=ROOT, env=env)


def verify(staged: bool) -> None:
    errors = project_checks.check(staged)
    if errors:
        raise ValueError("\n".join(errors))
    print("OK: scope, evidence links, scenarios, contracts, repository hygiene and CI references")


def lean(action: str = "build") -> None:
    """Use the same isolated symbol settings for development builds and tests."""
    if action not in ("build", "test"):
        raise ValueError("Unsupported lean action")
    flags = ["--config", 'profile.dev.package."*".debug=0',
             "--config", 'profile.test.package."*".debug=0']
    run("cargo", *flags, action, "--workspace", "--locked", "--offline",
        extra={"CARGO_TARGET_DIR": str(ROOT / "target" / "lean")})


def editor_tests() -> None:
    """Exercise the receiver against an in-memory editor with Node built-ins only."""
    env = environment()
    for key in ("NODE_OPTIONS", "NODE_PATH"):
        env.pop(key, None)
    fixtures = sorted(p.relative_to(ROOT).as_posix() for p in (ROOT / "tests/vscode").glob("*.test.js"))
    if not fixtures:
        raise ValueError("editor tests are missing")
    for source in sorted((ROOT / "apps/vscode").glob("*.js")):
        subprocess.run(["node", "--check", source.relative_to(ROOT).as_posix()],
                       cwd=ROOT, env=env, check=True, timeout=30)
    subprocess.run(["node", "--test", "--test-concurrency=1", *fixtures],
                   cwd=ROOT, env=env, check=True, timeout=90)
    run(sys.executable, "-B", "tools/build_editor.py", "--verify-only")


def fast() -> None:
    """Local feedback only. Deliberately separate from CI and the push hook."""
    run("cargo", "fmt", "--all", "--", "--check")
    run("cargo", "check", "--workspace", "--all-targets", "--all-features", "--locked", "--offline")
    run("cargo", "test", "--locked", "--offline", "-p", "moteshift-core")


def rust() -> None:
    run("cargo", "fmt", "--all", "--", "--check")
    run("cargo", "clippy", "--workspace", "--all-targets", "--all-features", "--locked", "--", "-D", "warnings")
    run("cargo", "test", "--workspace", "--all-features", "--locked")
    run("cargo", "test", "--example", "m0-replay", "--locked")
    if sys.platform in {"darwin", "win32"}:
        run("cargo", "run", "--locked", "--offline", "-p", "moteshift-desktop", "--", "--native-test")
        run("cargo", "run", "--locked", "--offline", "-p", "moteshift-desktop", "--", "--self-test")
        run("cargo", "run", "--locked", "--offline", "-p", "moteshift-desktop", "--", "--resident-test")
    run("cargo", "doc", "--workspace", "--all-features", "--locked", "--no-deps",
        extra={"RUSTDOCFLAGS": "-D warnings"})


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=["doctor", "verify", "staged", "test", "fast", "lean", "lean-test", "rust", "check", "m0",
                                        "history-check", "pre-push", "source-check", "release-check"])
    parser.add_argument("--manifest", type=Path, help="local evidence manifest for release-check")
    args = parser.parse_args()
    try:
        task = args.task
        if task == "history-check":
            history.check()
        if task == "pre-push":
            history.check(sys.stdin)
            task = "check"
        if task == "doctor":
            print("Python", sys.version.split()[0])
            env = environment()
            for name in ("git", "rustc", "cargo", "cargo-fmt", "cargo-clippy", "node"):
                if not shutil.which(name, path=env["PATH"]):
                    raise ValueError(f"{name} unavailable. See CONTRIBUTING.md")
            run("git", "--version")
            run("node", "--version")
            run("rustc", "-Vv")
            run("cargo", "--version")
            run("cargo", "fmt", "--version")
            run("cargo", "clippy", "--version")
        if task in {"verify", "staged", "check", "m0", "source-check", "release-check"}:
            verify(task == "staged")
        if task in {"lean", "lean-test"}:
            lean("test" if task == "lean-test" else "build")
        if task == "fast":
            fast()
            print("Local feedback only. Run check before committing.")
        if task in {"test", "check"}:
            run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests", "-v")
            editor_tests()
        if task in {"rust", "check"}:
            rust()
        if task in {"m0", "check"}:
            replay.run(environment(), verbose=task == "m0")
            if sys.platform == "darwin":
                run(sys.executable, "-B", "tools/mac_probe.py", "self-test")
            elif sys.platform == "win32":
                run(sys.executable, "-B", "tools/windows_probe.py", "self-test")
        if task == "source-check":
            print("Source-only archive verified:", release.verify_archive(), "paths")
        if task == "release-check":
            release.preflight(args.manifest)
            print("Manifest and digest checks only. Signatures and approval still require human review.")
        print(f"OK: {task}. No hardware test or release performed.")
        return 0
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired, ValueError) as exc:
        print(f"STOP: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
