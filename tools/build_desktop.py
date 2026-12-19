"""Create local development builds. Never install, notarize, tag or publish."""

from __future__ import annotations

import argparse
import json
import os
import plistlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

import dev
import icon
from release import file_hash

ROOT = Path(__file__).resolve().parents[1]


def checked(*cmd, **kwargs):
    return subprocess.run(cmd, env=dev.environment(), check=True, **kwargs)


def notices(destination: Path, host: str) -> None:
    meta = json.loads(checked("cargo", "metadata", "--format-version=1", "--filter-platform", host,
                              "--locked", cwd=ROOT, stdout=subprocess.PIPE).stdout)
    groups = []
    for dep in sorted(meta["packages"], key=lambda row: (row["name"], row["version"])):
        if not dep["source"]:
            continue
        section = [dep["name"] + " " + dep["version"], dep.get("license") or "See license file",
                   dep.get("repository") or "https://crates.io/crates/" + dep["name"]]
        path = Path(dep["manifest_path"]).parent
        for item in sorted(path.iterdir()):
            if (item.is_file() and not item.is_symlink() and item.stat().st_size <= 200000
                    and item.name.lower().startswith(("license", "copying", "notice", "copyright", "licence"))):
                section.append(item.read_text(encoding="utf-8", errors="replace"))
        groups.append("\n".join(section))
    destination.write_text("\n\n".join(groups) + "\n", encoding="utf-8")


def smoke(program: Path) -> None:
    """Require the built program, resources and child launch path to agree."""
    for mode, seconds in [("--native-test", 45), ("--self-test", 60), ("--resident-test", 90)]:
        checked(program, mode, timeout=seconds)


def mac(root: Path, binary: Path, host: str) -> Path:
    app = root / "MoteShift.app"
    contents = app / "Contents"
    resources = contents / "Resources"
    resources.mkdir(parents=True)
    (contents / "MacOS").mkdir()
    program = contents / "MacOS" / "MoteShift"
    shutil.copyfile(binary, program)
    program.chmod(0o755)
    with (contents / "Info.plist").open("wb") as stream:
        plistlib.dump({
            "CFBundleExecutable": "MoteShift",
            "CFBundleIdentifier": "io.github.kangyishuai.MoteShift",
            "CFBundleName": "MoteShift", "CFBundleDisplayName": "轻遥 MoteShift",
            "CFBundleShortVersionString": "0.0.0", "CFBundleVersion": "1",
            "CFBundleIconFile": "MoteShift.icns", "CFBundlePackageType": "APPL",
            "NSHighResolutionCapable": True, "LSMinimumSystemVersion": "14.0",
            "NSBluetoothAlwaysUsageDescription": "核对你选择的遥控器及其语音通路。需要在轻遥内主动开始收音。",
            "NSMicrophoneUsageDescription": "仅在你选择电脑麦克风并主动录音时，用于口述文字。",
            "NSAppleEventsUsageDescription": "仅在你主动选择播放器时核对播放状态，执行你确认的播放、进度或音量操作。",
            "NSBonjourServices": ["_moteshift._tcp"],
            "NSLocalNetworkUsageDescription": "在你启用双机互联后查找和连接经确认的电脑。",
        }, stream)
    checked("iconutil", "-c", "icns", icon.mac(root), "-o", resources / "MoteShift.icns")
    notices(resources / "ThirdPartyNotices.txt", host)
    checked("codesign", "--force", "--sign", "-", app)
    checked("codesign", "--verify", "--strict", app)
    smoke(program)
    return app


def windows(root: Path, binary: Path, host: str) -> Path:
    folder = root / "MoteShift"
    folder.mkdir()
    shutil.copy2(binary, folder / "MoteShift.exe")
    (folder / "MoteShift.ico").write_bytes(icon.windows())
    notices(folder / "ThirdPartyNotices.txt", host)
    smoke(folder / "MoteShift.exe")
    return folder


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debug", action="store_true", help="use the debug profile for a fast local smoke build")
    args = parser.parse_args()
    if sys.platform not in {"darwin", "win32"}:
        raise ValueError("Build on macOS arm64 or Windows x64")
    details = checked("rustc", "-vV", cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8").stdout
    host = next(x.partition(": ")[2] for x in details.splitlines() if x.startswith("host: "))
    if host not in {"aarch64-apple-darwin", "x86_64-pc-windows-msvc"}:
        raise ValueError("Unsupported development host")
    profile = "debug" if args.debug else "release"
    command = ["cargo", "build", "--locked", "-p", "moteshift-desktop", "--message-format=json-render-diagnostics"]
    if not args.debug:
        command.append("--release")
    result = checked(*command, cwd=ROOT, stdout=subprocess.PIPE)
    records = (json.loads(line) for line in result.stdout.splitlines())
    binary = Path(next(r["executable"] for r in records
                       if r.get("executable") and r.get("target", {}).get("name") == "moteshift-desktop"))
    sha = checked("git", "rev-parse", "--short=12", "HEAD", cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8").stdout.strip()
    name = "macos-arm64" if sys.platform == "darwin" else "windows-x64"
    base = ROOT / "outputs" / "builds" / name
    base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=base) as directory:
        scratch = Path(directory)
        app = mac(scratch, binary, host) if sys.platform == "darwin" else windows(scratch, binary, host)
        final = base / f"{sha}-{profile}-{file_hash(binary)[:10]}"
        if final.exists():
            raise ValueError(f"Already built. Kept the previous folder intact: {final}")
        staged = scratch / "bundle"
        staged.mkdir()
        app = app.rename(staged / app.name)
        archive = staged / f"MoteShift-{name}-{sha}.zip"
        if sys.platform == "darwin":
            checked("ditto", "-c", "-k", "--keepParent", app, archive)
        else:
            with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as stream:
                for item in sorted(app.iterdir()):
                    stream.write(item, item.relative_to(staged))
        with zipfile.ZipFile(archive) as package:
            if package.testzip() is not None:
                raise ValueError("Package CRC mismatch")
        (staged / "SHA256SUMS").write_text(f"{file_hash(archive)}  {archive.name}\n", encoding="utf-8")
        staged.rename(final)
        print(final / app.name)
        print(final / archive.name)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
        sys.exit(f"STOP: {exc}")
