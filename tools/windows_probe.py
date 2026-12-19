"""Compile a Windows x64 foreground experiment. CI only exercises synthetic counters."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
MODES = ("self-test", "inventory", "window")

BUILD = r"""@echo off
setlocal DisableDelayedExpansion
cd /d "%MOTE_ROOT%"
if errorlevel 1 exit /b 1
call "%MOTE_VCVARS%"
if errorlevel 1 exit /b 1
cl.exe /nologo /std:c++17 /utf-8 /W4 /WX /EHsc /DUNICODE /D_UNICODE /Fo"%MOTE_OUTPUT%\KeyCheck.obj" /Fe"%MOTE_OUTPUT%\KeyCheck.exe" "%MOTE_SOURCE%" user32.lib gdi32.lib hid.lib
exit /b %errorlevel%
"""


def run(mode: str) -> None:
    if mode not in MODES or sys.platform != "win32":
        raise ValueError("Windows x64 with MSVC is required")
    if mode != "self-test" and os.environ.get("CI"):
        raise ValueError("CI cannot run hardware probes")
    if mode != "self-test":
        import ctypes
        if ctypes.windll.shell32.IsUserAnAdmin():
            raise ValueError("Use a regular non-elevated session")
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    root = subprocess.check_output([
        vswhere, "-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
        "-property", "installationPath", "-utf8",
    ], encoding="utf-8-sig").strip()
    vcvars = Path(root) / "VC/Auxiliary/Build/vcvars64.bat"
    if not root or not vcvars.is_file():
        raise ValueError("Visual Studio C++ x64 build tools and Windows SDK required")
    source = ROOT / "platform/windows/m0/KeyCheck.cpp"
    with TemporaryDirectory(prefix="moteshift-win-") as name:
        scratch = Path(name)
        # MSVC helpers may outlive the compiler and pin their working directory.
        # Keep object files inside the scratch directory but never launch tools there.
        env = dict(os.environ, MOTE_VCVARS=str(vcvars), MOTE_SOURCE=str(source),
                   MOTE_ROOT=str(ROOT), MOTE_OUTPUT=name)
        (scratch / "build.cmd").write_text(BUILD, encoding="ascii")
        interpreter = Path(os.environ["SystemRoot"]) / "System32/cmd.exe"
        subprocess.run([interpreter, "/d", "/c", "build.cmd"], cwd=scratch, env=env, check=True)
        subprocess.run([scratch / "KeyCheck.exe", "--" + mode], cwd=ROOT, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=MODES)
    try:
        run(parser.parse_args().mode)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"STOP: {exc}")
