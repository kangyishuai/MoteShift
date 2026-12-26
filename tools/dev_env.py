"""Use the same trusted project toolchain for checks and measurements."""

from __future__ import annotations

from contextlib import contextmanager
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile
import time
from typing import Iterator


def workspace_environment(root: Path) -> dict[str, str]:
    env = dict(os.environ)
    local = root / "local" / "tools"
    # This machine may use an isolated rustup installation. CI only trusts its runner.
    if not env.get("CI") and (local / "rustup" / "toolchains").is_dir():
        env.update(CARGO_HOME=str(local / "cargo"), RUSTUP_HOME=str(local / "rustup"))
        bin_dir = str(local / "cargo" / "bin")
        if env["PATH"].split(os.pathsep, 1)[0] != bin_dir:
            env["PATH"] = os.pathsep.join([bin_dir, env["PATH"]])
    return env


def network_scratch_file(root: Path, path: Path) -> bool:
    """Narrow WinError 5 handling to the disposable browser network cache."""
    try:
        parts = path.relative_to(root / "temporary").parts
    except ValueError:
        return False
    return (len(parts) == 6 and re.fullmatch(r"moteshift-selftest-[0-9]{1,20}", parts[0]) is not None
            and parts[1:5] == ("WebView2", "EBWebView", "Default", "Network")
            and ":" not in parts[5] and path.suffix.lower() == ".tmp")


def remove_launch_root(root: Path, original: os.stat_result) -> None:
    """Only the temporary directory gets retries, never the self-test."""
    delays = (0.05, 0.1, 0.2, 0.4, 0.8, 1.0, 1.5)
    for attempt in range(len(delays) + 1):
        try:
            current = root.lstat()
        except FileNotFoundError:
            return
        if (not stat.S_ISDIR(current.st_mode) or not os.path.samestat(original, current)
                or getattr(current, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
            raise ValueError("Temporary launch directory changed during cleanup")
        try:
            shutil.rmtree(root)
            return
        except OSError as error:
            code = getattr(error, "winerror", None)
            # WebView2 can still rotate its temporary files while exiting.
            # Before Python 3.13 rmtree also propagates missing descendants.
            path = Path(os.fsdecode(error.filename)) if error.filename else None
            rotation = (code in (2, 3, 145) and path is not None and ".." not in path.parts
                        and path.is_relative_to(root / "temporary"))
            # A temporary network file may briefly deny deletion after
            # WebView2 exits. Never change permissions or suppress the error.
            pending = code == 5 and path is not None and network_scratch_file(root, path)
            if attempt == len(delays) or (code != 32 and not rotation and not pending):
                raise
            time.sleep(delays[attempt])


@contextmanager
def desktop_launch(prefix: str) -> Iterator[tuple[Path, dict[str, str]]]:
    """Use a fresh empty working directory, independent of the web runtime's temp area."""
    if sys.platform != "win32":
        with tempfile.TemporaryDirectory(prefix=prefix) as folder:
            yield Path(folder), {}
        return
    root = Path(tempfile.mkdtemp(prefix=prefix)).absolute()
    original = root.lstat()
    try:
        work, scratch = root / "working", root / "temporary"
        work.mkdir()
        scratch.mkdir()
        yield work, dict.fromkeys(("TEMP", "TMP", "TMPDIR"), str(scratch))
    except BaseException:
        # Keep the launch error and exit status visible even if cleanup fails too.
        try:
            remove_launch_root(root, original)
        except (OSError, ValueError) as error:
            print(f"Temporary launch cleanup failed: {error}", file=sys.stderr)
        raise
    else:
        remove_launch_root(root, original)
