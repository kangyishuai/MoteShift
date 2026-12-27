"""Read resource counters for one running, verified MoteShift development build.

No application launch, tray interaction, global input capture or system changes.
The paired run observes a manual open and close. Only emit validated anonymous
counters, never a PID, executable path, command line or window title.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

if __package__:
    from . import tray_report as report
else:
    import tray_report as report


def verify_program(path: Path, digest: str, host: str) -> Path:
    expected = {"darwin": "MoteShift", "win32": "MoteShift.exe"}
    if (host not in expected or not path.is_absolute() or path.name != expected[host]
            or not re.fullmatch("[0-9a-f]{64}", digest) or path.is_symlink()
            or not path.is_file() or not 0 < path.stat().st_size < 512 * 1024 * 1024):
        raise ValueError("Invalid measurement target")
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(65536), b""):
            result.update(chunk)
    if result.hexdigest() != digest:
        raise ValueError("Different build")
    return path.resolve(strict=True)


def sample(meter, *, window=False, clock=time.monotonic_ns, wait=time.sleep) -> list[dict]:
    """Read relative times only. Membership proofs stay in this process."""
    origin = clock()
    rows = []
    previous = None
    workspace = None
    for index in range(report.COUNT):
        if index:
            wait(max(0, origin + index * report.STEP - clock()) / report.SECOND)
        current, members = meter.take()
        if not index:
            baseline = current
            if window:
                workspace = meter.window
        if window and (workspace is None or workspace != meter.window):
            raise ValueError("Workspace changed during observation")
        row = {key: current[key] - baseline[key] for key in
               ("elapsed_ns", "awake_ns", "started", "exited", "cpu_ns")}
        row.update(members=len(members), changed=previous is not None and previous != members,
                   parts=current["parts"])
        if ("workspace" in row["parts"]) != window:
            raise ValueError("Window state changed")
        rows.append(row)
        previous = members
    report.summarize(rows, meter.platform, window=window)
    return rows


def until_closed(meter, *, clock=time.monotonic_ns, wait=time.sleep) -> None:
    """Keep descendant handles through a genuine manual workspace cycle."""
    deadline = clock() + 1200 * report.SECOND
    owner = first = last = None
    while clock() < deadline:
        point, _ = meter.take()
        if "workspace" in point["parts"]:
            if point["parts"]["workspace"]["count"] != 1 or meter.window is None:
                raise ValueError("Ambiguous workspace")
            if first is None:
                first, owner = clock(), meter.window
            if meter.window != owner:
                raise ValueError("Workspace replaced")
            last = clock()
        elif first is not None:
            if last - first < 15 * report.SECOND:
                raise ValueError("Workspace lifetime too short")
            for _ in range(10):
                wait(1)
                if "workspace" in meter.take()[0]["parts"]:
                    raise ValueError("Unexpected reopen during cooldown")
            return
        wait(0.75)
    raise ValueError("No complete manual cycle")


def observe(meter, mode: str) -> dict:
    if mode not in ("tray", "window", "cycle"):
        raise ValueError("Invalid mode")
    rows = sample(meter, window=mode == "window")
    if mode != "cycle":
        return {mode: rows}
    print("Open the workspace from the tray, leave it open for 20 seconds, then close the main window.",
          file=sys.stderr, flush=True)
    until_closed(meter)
    print("Observing the tray after close. Leave the workspace closed.", file=sys.stderr, flush=True)
    return {"fresh": rows, "closed": sample(meter)}


def live(pid: int, program: Path, digest: str, mode: str) -> dict:
    if os.environ.get("CI") or type(pid) is not int or not 1 < pid < 2**31 or pid == os.getpid():
        raise ValueError("Only use the selected desktop outside CI")
    if sys.platform == "darwin":
        if os.geteuid() == 0 or os.getuid() != os.geteuid():
            raise ValueError("Use a non-elevated desktop")
        if __package__:
            from .tray_mac import MacMeter as Meter
        else:
            from tray_mac import MacMeter as Meter
    elif sys.platform == "win32":
        import ctypes
        if ctypes.windll.shell32.IsUserAnAdmin():
            raise ValueError("Use a non-elevated desktop")
        if __package__:
            from .tray_win import WindowsMeter as Meter
        else:
            from tray_win import WindowsMeter as Meter
    else:
        raise ValueError("Unsupported platform")
    target = verify_program(program, digest, sys.platform)
    with Meter(pid, target) as meter:
        rows = observe(meter, mode)
        meter.verify()
        verify_program(program, digest, sys.platform)
    return rows


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", required=True)
    parser.add_argument("--pid", type=int, required=True, help="running MoteShift tray PID")
    parser.add_argument("--program", type=Path, required=True, help="absolute path to the dev executable")
    parser.add_argument("--sha256", required=True, help="previously verified SHA-256 for this executable")
    parser.add_argument("--mode", required=True, choices=("tray", "window", "cycle"))
    parser.add_argument("--output", type=Path, required=True, help="new, private local results directory")
    args = parser.parse_args()
    try:
        if args.output.exists() or args.output.is_symlink():
            raise ValueError("The output already exists")
        data = live(args.pid, args.program, args.sha256, args.mode)
        args.output.mkdir(mode=0o700)
        for name, rows in data.items():
            with (args.output / (name + ".jsonl")).open("x", encoding="utf-8", newline="\n") as out:
                for row in rows:
                    out.write(json.dumps(row, sort_keys=True, separators=(",", ":")) + "\n")
    except (OSError, ValueError, ImportError, AttributeError, RuntimeError, subprocess.SubprocessError):
        print("STOP: cannot confirm a complete observation. Verify the program, permissions and tray state.",
              file=sys.stderr)
        return 1
    print("Verified local resource counters only. No device operation or release.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
