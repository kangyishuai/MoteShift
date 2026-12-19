"""Verify the four model checkers against isolated, deliberately broken copies.

This command never edits the original checkout. A compile error, unrelated test
failure, missing witness, or a passing mutant is a failure of this experiment.
"""

from __future__ import annotations

import contextlib
from dataclasses import dataclass
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


@dataclass(frozen=True)
class Fault:
    file: str
    test: str
    before: str
    after: str
    violation: str


CASES = (
    Fault("input", "presses::single_physical_press", "            return route;",
          "            if edge == Edge::Repeat && route == Route::Suppress { return Route::Panel; }\n"
          "            return route;", "duplicate decision or transferred physical owner"),
    Fault("audio", "voice::receiver_cut_is_local",
          "if self.lease.release(id.epoch, id.segment) {\n"
          "            self.stream = None;\n            self.queue = Queue::default();",
          "if self.lease.release(id.epoch, id.segment) {\n            self.stream = None;",
          "read after receiver cut or lost an authorized frame"),
    Fault("draft", "drafts::switching_never_retargets_or_reopens_the_original",
          "batch.sealed = true;", "batch.sealed = false;",
          "sealed, consumed, unordered or incomplete write candidate"),
    Fault("agent", "conversations::loss_of_receipt_never_authorizes_a_retry",
          "if self.blocked(target)", "if !target.known()",
          "new outbound permission with no durable authority"),
)


@contextlib.contextmanager
def mutate(path: Path, fault: Fault):
    source = path.read_text(encoding="utf-8")
    if source.count(fault.before) != 1:
        raise ValueError(f"{fault.file}: mutation point missing or ambiguous")
    try:
        path.write_text(source.replace(fault.before, fault.after), encoding="utf-8")
        yield
    finally:
        path.write_text(source, encoding="utf-8")


def witness(result: subprocess.CompletedProcess, fault: Fault) -> str:
    trace = next((line for line in result.stdout.splitlines()
                  if "counterexample " in line and fault.violation in line), None)
    if (result.returncode != 101 or "FAILED. 0 passed; 1 failed;" not in result.stdout
            or f"contracts::{fault.test}" not in result.stdout or trace is None):
        raise ValueError(f"{fault.file}: required counterexample was not observed")
    return trace[trace.index("counterexample "):].rstrip('"')


def verify(root: Path, environment: dict) -> None:
    with tempfile.TemporaryDirectory(prefix="moteshift-check-") as raw:
        folder = Path(raw)
        core = folder / "crates/moteshift-core"
        src = core / "src"
        manifest = (root / "Cargo.toml").read_text(encoding="utf-8")
        isolated, changes = re.subn(r"(?m)^members = .*$", 'members = ["crates/moteshift-core"]', manifest)
        if changes != 1:
            raise ValueError("Unexpected workspace manifest")
        (folder / "Cargo.toml").write_text(isolated, encoding="utf-8")
        shutil.copyfile(root / "rust-toolchain.toml", folder / "rust-toolchain.toml")
        original = root / "crates/moteshift-core"
        for path in [original / "Cargo.toml", *(original / "src").rglob("*.rs")]:
            if path.is_symlink() or not path.resolve().is_relative_to(original.resolve()):
                raise ValueError("Unexpected core link")
            target = core / path.relative_to(original)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
        env = dict(environment, CARGO_TARGET_DIR=str(folder / "target"), CARGO_NET_OFFLINE="true",
                   CARGO_TERM_COLOR="never", RUST_BACKTRACE="0")

        def run(*args):
            return subprocess.run(["cargo", *args], cwd=folder, env=env, text=True, timeout=180,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  encoding="utf-8", errors="replace")

        run("generate-lockfile", "--offline").check_returncode()
        command = ["test", "--locked", "--offline", "--lib"]
        baseline = run(*command, "contracts::")
        if baseline.returncode or any(f"contracts::{f.test} ... ok" not in baseline.stdout for f in CASES):
            raise ValueError("Baseline contracts did not pass")
        for fault in CASES:
            with mutate(src / f"{fault.file}.rs", fault):
                result = run(*command, f"contracts::{fault.test}", "--", "--exact")
                print(f"{fault.file} {witness(result, fault)}")


if __name__ == "__main__":
    import dev
    try:
        verify(Path(__file__).resolve().parents[1], dev.environment())
    except (ValueError, subprocess.SubprocessError, OSError) as error:
        print(f"STOP: {error}", file=sys.stderr)
        sys.exit(1)
