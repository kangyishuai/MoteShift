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

FLAGS = ("/nologo", "/std:c++17", "/utf-8", "/W4", "/WX", "/EHsc", "/DUNICODE", "/D_UNICODE")
LIBRARIES = ("user32.lib", "gdi32.lib", "hid.lib")

BUILD = rf"""@echo off
setlocal DisableDelayedExpansion
cd /d "%MOTE_ROOT%"
if errorlevel 1 exit /b 1
call "%MOTE_VCVARS%"
if errorlevel 1 exit /b 1
cl.exe {' '.join(FLAGS)} /Fo"%MOTE_OUTPUT%\KeyCheck.obj" /Fe"%MOTE_OUTPUT%\KeyCheck.exe" "%MOTE_SOURCE%" {' '.join(LIBRARIES)}
exit /b %errorlevel%
"""


def prepared_compiler() -> Path | None:
    """Only use an explicitly prepared local MSVC environment outside CI."""
    choice = os.environ.get("MOTESHIFT_USE_MSVC_ENV")
    if os.environ.get("CI") or not choice:
        return None
    location = os.environ.get("VCToolsInstallDir", "")
    root = Path(location)
    if (choice != "1" or location.replace("\\", "/").startswith("//") or not root.is_absolute()
            or not all(os.environ.get(k, "").strip() for k in ("INCLUDE", "LIB"))):
        raise ValueError("Expected a prepared x64 MSVC environment with VCToolsInstallDir, INCLUDE and LIB")
    host = root / "bin/Hostx64/x64"
    if not all((host / name).is_file() for name in ("cl.exe", "link.exe")):
        raise ValueError("Missing x64 MSVC compiler or linker")
    return host / "cl.exe"


def compile_probe(scratch: Path) -> Path:
    source = ROOT / "platform/windows/m0/KeyCheck.cpp"
    program = scratch / "KeyCheck.exe"
    compiler = prepared_compiler()
    if compiler:
        # Do not interpolate user-provided paths in a shell command. Keep
        # local compiler flags from overriding the probe's warning policy.
        env = {k: v for k, v in os.environ.items() if k.upper() not in {"CL", "_CL_", "LINK", "_LINK_"}}
        env["PATH"] = os.pathsep.join(filter(None, (str(compiler.parent), env.get("PATH"))))
        subprocess.run([compiler, *FLAGS, f"/Fo{program.with_suffix('.obj')}", f"/Fe{program}",
                        source, *LIBRARIES], cwd=ROOT, env=env, check=True)
        return program
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    root = subprocess.check_output([
        vswhere, "-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
        "-property", "installationPath", "-utf8",
    ], encoding="utf-8-sig").strip()
    vcvars = Path(root) / "VC/Auxiliary/Build/vcvars64.bat"
    if not root or not vcvars.is_file():
        raise ValueError("Visual Studio C++ x64 build tools and Windows SDK required")
    env = dict(os.environ, MOTE_VCVARS=str(vcvars), MOTE_SOURCE=str(source),
               MOTE_ROOT=str(ROOT), MOTE_OUTPUT=str(scratch))
    (scratch / "build.cmd").write_text(BUILD, encoding="ascii")
    interpreter = Path(os.environ["SystemRoot"]) / "System32/cmd.exe"
    subprocess.run([interpreter, "/d", "/c", "build.cmd"], cwd=scratch, env=env, check=True)
    return program


def run(mode: str) -> None:
    if mode not in MODES or sys.platform != "win32":
        raise ValueError("Windows x64 with MSVC is required")
    if mode != "self-test" and os.environ.get("CI"):
        raise ValueError("CI cannot run hardware probes")
    if mode != "self-test":
        import ctypes
        if ctypes.windll.shell32.IsUserAnAdmin():
            raise ValueError("Use a regular non-elevated session")
    # MSVC helpers may outlive the compiler and pin their working directory.
    # Keep object files inside scratch but launch the compiler and probe at ROOT.
    with TemporaryDirectory(prefix="moteshift-win-") as name:
        program = compile_probe(Path(name))
        subprocess.run([program, "--" + mode], cwd=ROOT, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=MODES)
    try:
        run(parser.parse_args().mode)
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"STOP: {exc}")
