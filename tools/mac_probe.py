"""Build passive M0 checks or run a single explicitly requested macOS hardware probe."""

from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "platform/macos/m0"
MODES = ("self-test", "inventory", "window", "foreground", "isolation", "services", "voice")
BUNDLE_ID = "io.github.kangyishuai.MoteShift.M0"


def build(name: str, dest: Path) -> None:
    command = ["xcrun", "clang", "-Wall", "-Wextra", "-Werror", "-fobjc-arc", "-O1",
               "-framework", "AppKit", "-framework", "IOKit"]
    if name == "MoteShiftVoice":
        command.extend(["-framework", "CoreBluetooth"])
    subprocess.run([*command, str(SOURCE / (name + ".m")), "-o", str(dest)], check=True)


def voice_bundle() -> Path:
    # Separate versions. Never overwrite an installed or running application.
    digest = hashlib.sha256()
    for file in ("MoteShiftVoice.m", "Signal.h", "Info.plist"):
        digest.update((SOURCE / file).read_bytes())
    parent = ROOT / "local/tools/m0" / digest.hexdigest()[:16]
    app = parent / "MoteShift M0.app"
    if not app.exists():
        parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            stage = Path(directory) / app.name
            executable = stage / "Contents/MacOS/MoteShiftVoice"
            executable.parent.mkdir(parents=True)
            build("MoteShiftVoice", executable)
            shutil.copyfile(SOURCE / "Info.plist", stage / "Contents/Info.plist")
            subprocess.run(["codesign", "--force", "--sign", "-", "--identifier", BUNDLE_ID, stage], check=True)
            stage.rename(app)
    subprocess.run(["codesign", "--verify", "--strict", app], check=True)
    return app


def completed(mode: str, text: str) -> bool:
    """Only an explicit positive terminal result constitutes a usable sample."""
    records = [line.split()[0] for line in text.splitlines() if line.startswith("result=")]
    if mode == "services":
        return records == ["result=inventory_only"]
    return records == ["result=remote_stop"] and "remote_stop=confirmed" in text.splitlines()


def run(mode: str) -> None:
    if mode not in MODES or sys.platform != "darwin":
        raise ValueError("A macOS host and supported mode are required")
    if mode != "self-test" and (os.environ.get("CI") or os.getuid() == 0):
        raise ValueError("Device checks require a non-root interactive Mac, outside CI")
    with tempfile.TemporaryDirectory(prefix="moteshift-mac-") as folder:
        scratch = Path(folder)
        if mode in {"services", "voice"}:
            results = scratch / "counters.txt"
            results.touch(mode=0o600)
            subprocess.run(["/usr/bin/open", "-W", "--stdout", results, voice_bundle(),
                            "--args", "--" + mode], check=True)
            text = results.read_text(encoding="utf-8")
            if "result=" not in text:
                raise ValueError("No completed observation. Close any prior probe and check permissions.")
            print(text, end="")
            if not completed(mode, text):
                raise ValueError("Test ended without a verified result")
            return
        keys = scratch / "KeyCheck"
        build("KeyCheck", keys)
        subprocess.run([keys, "--" + mode], check=True)
        if mode == "self-test":
            executable = scratch / "MoteShiftVoice"
            build("MoteShiftVoice", executable)
            subprocess.run([executable, "--self-test"], check=True)
            subprocess.run(["plutil", "-lint", SOURCE / "Info.plist"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=MODES)
    try:
        run(parser.parse_args().mode)
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"STOP: {exc}")
