"""Create local development builds. Never install, notarize, tag or publish."""

from __future__ import annotations

import argparse
import json
import os
import plistlib
from pathlib import Path
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

import dev
import dev_env
import icon
import idle_report
import ordinary_report
from release import file_hash

ROOT = Path(__file__).resolve().parents[1]


def checked(*cmd, build_source=None, launch_env=None, **kwargs):
    environment = dev.environment()
    if launch_env:
        environment.update(launch_env)
    environment.pop("MOTESHIFT_BUILD_SOURCE", None)
    if build_source is not None:
        if not re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?|local-[0-9a-f]{12}", build_source):
            raise ValueError("Expected a source commit or local build number")
        environment["MOTESHIFT_BUILD_SOURCE"] = build_source
    environment["CARGO_NET_OFFLINE"] = "true"
    if sys.platform == "darwin":
        environment["MACOSX_DEPLOYMENT_TARGET"] = "14.0"
    return subprocess.run(cmd, env=environment, check=True, **kwargs)


def checkout() -> str | None:
    """Label only a clean project checkout, never a containing repository."""
    if not (ROOT / ".git").exists():
        return None
    def git(*args):
        return checked("git", *args, cwd=ROOT, stdout=subprocess.PIPE).stdout
    if git("rev-parse", "--show-prefix").strip() or git("status", "--porcelain", "--untracked-files=normal"):
        return None
    commit = git("rev-parse", "--verify", "HEAD").strip()
    if not re.fullmatch(rb"[0-9a-f]{40}(?:[0-9a-f]{24})?", commit):
        raise ValueError("Expected a full source commit")
    return commit.decode("ascii")


def notices(destination: Path, host: str) -> None:
    meta = json.loads(checked("cargo", "metadata", "--format-version=1", "--filter-platform", host,
                              "--locked", "--offline", cwd=ROOT, stdout=subprocess.PIPE).stdout)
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


def smoke(program: Path, debug: bool, source: str | None) -> None:
    """Check the running binary's own label, resources and child launch path."""
    apple = program.name == "MoteShift"
    identity = {"source": source, "profile": "debug" if debug else "release",
                "platform": "macos" if apple else "windows", "arch": "aarch64" if apple else "x86_64"}
    # Older executables ignored extra arguments to --native-test. Reject
    # them even if they otherwise pass every launch test.
    wrong = {**identity, "source": None if source else "0" * 40}
    with dev_env.desktop_launch("mote smoke ") as (cwd, env):
        try:
            checked(program.resolve(strict=True), "--native-test", json.dumps(wrong),
                    timeout=45, cwd=cwd, launch_env=env, stderr=subprocess.PIPE)
        except subprocess.CalledProcessError as exc:
            if exc.returncode != 65:
                raise
        else:
            raise ValueError("Desktop accepted a mismatched development build identity")
    stamp = json.dumps(identity)
    for mode, seconds in [("--native-test", 45), ("--self-test", 60), ("--resident-test", 90)]:
        with dev_env.desktop_launch("mote smoke ") as (cwd, env):
            extra = [stamp] if mode == "--native-test" else []
            checked(program.resolve(strict=True), mode, *extra, timeout=seconds, cwd=cwd, launch_env=env)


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
    return app


def windows(root: Path, binary: Path, host: str) -> Path:
    folder = root / "MoteShift"
    folder.mkdir()
    shutil.copy2(binary, folder / "MoteShift.exe")
    (folder / "MoteShift.ico").write_bytes(icon.windows())
    notices(folder / "ThirdPartyNotices.txt", host)
    return folder


# This is the exact development bundle contract, not a general ZIP extractor.
MAC = "MoteShift.app"
WIN = "MoteShift"
PROGRAMS = {MAC: "Contents/MacOS/MoteShift", WIN: "MoteShift.exe"}
REQUIRED = {
    MAC: {PROGRAMS[MAC], "Contents/Info.plist", "Contents/_CodeSignature/CodeResources",
          "Contents/Resources/MoteShift.icns", "Contents/Resources/ThirdPartyNotices.txt"},
    WIN: {PROGRAMS[WIN], "MoteShift.ico", "ThirdPartyNotices.txt"},
}


def inventory(app: Path) -> dict[str, tuple[int, str]]:
    """Reject omissions, unexpected files, links and untracked metadata."""
    if app.name not in REQUIRED or app.is_symlink() or not app.is_dir():
        raise ValueError("Unexpected package root")
    expected = REQUIRED[app.name]
    directories = {folder for file in expected for folder in Path(file).parents}
    result = {}
    if app.name == WIN and (app / "MoteShift.exe.WebView2").exists():
        raise ValueError("WebView2 created its user data in the package")
    for path in app.rglob("*"):
        relative = path.relative_to(app)
        details = path.lstat()
        if path.is_symlink() or getattr(details, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise ValueError("Links are not allowed in the package")
        if path.is_dir() and relative in directories:
            continue
        if (relative.as_posix() not in expected or not stat.S_ISREG(details.st_mode)
                or details.st_size == 0 or details.st_nlink != 1):
            raise ValueError("Unexpected, empty or linked file in the package")
        result[path.relative_to(app.parent).as_posix()] = (details.st_size, file_hash(path))
    if len(result) != len(expected):
        raise ValueError("Missing program, resources, licensing information or signature")
    return result


def check_binary(app: Path, debug: bool) -> None:
    """Check the intended architecture and Mac resource seal on the delivered copy."""
    program = app / PROGRAMS[app.name]
    if app.name == MAC:
        if not program.stat().st_mode & stat.S_IXUSR:
            raise ValueError("Mac executable bit is missing")
        with (app / "Contents/Info.plist").open("rb") as stream:
            info = plistlib.load(stream)
        if (info.get("CFBundleExecutable") != program.name
                or info.get("CFBundleIdentifier") != "io.github.kangyishuai.MoteShift"
                or info.get("LSMinimumSystemVersion") != "14.0"):
            raise ValueError("Mac Info.plist does not describe the package")
        arch = checked("lipo", "-archs", program, stdout=subprocess.PIPE, text=True).stdout.strip()
        load = checked("otool", "-l", program, stdout=subprocess.PIPE, text=True).stdout
        if arch != "arm64" or not re.search(r"(?m)^\s*minos\s+14\.0(?:\.0)?\s*$", load):
            raise ValueError("Expected macOS arm64 with a deployment target of 14.0")
        checked("codesign", "--verify", "--strict", app)
    else:
        # Bounded DOS, COFF and PE32+ fields. No dependency on Visual Studio PATH.
        with program.open("rb") as stream:
            header = stream.read(64)
            if len(header) != 64 or not header.startswith(b"MZ"):
                raise ValueError("Missing Windows executable header")
            offset = int.from_bytes(header[60:64], "little")
            if not 64 <= offset <= program.stat().st_size - 24:
                raise ValueError("Invalid Windows executable offset")
            stream.seek(offset)
            coff = stream.read(24)
            if len(coff) != 24 or coff[:6] != b"PE\x00\x00\x64\x86":
                raise ValueError("Expected Windows x64")
            length = int.from_bytes(coff[20:22], "little")
            sections = int.from_bytes(coff[6:8], "little")
            if not 1 <= sections <= 96 or length < 112 or offset + 24 + length + 40 * sections > program.stat().st_size:
                raise ValueError("Incomplete Windows optional header or section table")
            optional = stream.read(112)
            if optional[:2] != b"\x0b\x02" or int.from_bytes(optional[68:70], "little") != (3 if debug else 2):
                raise ValueError("Expected PE32+ with the selected desktop subsystem")


def check_contents(archive: Path, expected: dict[str, tuple[int, str]]) -> None:
    """Only the known regular files at their exact paths may reach extraction."""
    with zipfile.ZipFile(archive) as package:
        members = package.infolist()
        if len(members) != len(expected) or {m.filename for m in members} != set(expected):
            raise ValueError("Unexpected, missing or duplicate ZIP entries")
        for member in members:
            size, _ = expected[member.filename]
            kind = stat.S_IFMT(member.external_attr >> 16)
            if (member.orig_filename != member.filename or member.is_dir() or member.file_size != size
                    or kind not in {0, stat.S_IFREG} or member.flag_bits & 1
                    or member.compress_type != zipfile.ZIP_DEFLATED):
                raise ValueError("Unexpected ZIP entry type, path, size or encoding")
        if package.testzip() is not None:
            raise ValueError("Package CRC mismatch")


def validate_wait(seconds: int | None) -> None:
    if seconds is not None and (type(seconds) is not int or not 5 <= seconds <= 86400):
        raise ValueError("Use 5 to 86400 idle seconds per mode")


def verify_copy(archive: Path, app: Path, expected: dict[str, tuple[int, str]], debug: bool,
                source: str | None = None, reopen_after: int | None = None,
                ordinary_pairs: int | None = None) -> dict[str, list[dict]]:
    """Keep counters only after all planned runs on the unchanged unpacked copy."""
    validate_wait(reopen_after)
    if ordinary_pairs is not None:
        plan = ordinary_report.schedule(ordinary_pairs)
        if reopen_after is None:
            raise ValueError("An ordinary comparison needs an idle period")
    else:
        plan = [("regular", "--cycle-test"), ("light", "--split-cycle-test")]
    digest = file_hash(archive)
    check_contents(archive, expected)
    with tempfile.TemporaryDirectory(prefix="mote check ", dir=archive.parent.parent) as raw:
        root = Path(raw)
        if app.name == MAC:
            checked("ditto", "-x", "-k", archive, root)
        else:
            with zipfile.ZipFile(archive) as package:
                package.extractall(root)
        copy = root / app.name
        def intact() -> None:
            if (list(root.iterdir()) != [copy] or inventory(copy) != expected
                    or archive.is_symlink() or not archive.is_file() or file_hash(archive) != digest):
                raise ValueError("Unpacked files or ZIP differ from the verified development bundle")
            check_binary(copy, debug)

        intact()
        program = copy / PROGRAMS[app.name]
        smoke(program, debug, source)
        intact()
        if reopen_after is None:
            return {}
        trials = {}
        expected_steps = None
        for name, mode in plan:
            if ordinary_pairs is not None:
                print("Hidden comparison", name, flush=True)
            # Worker diagnostics stay separate from product counters. Only run
            # the just-verified copy, never an executable path supplied by a user.
            with dev_env.desktop_launch("mote cycles ") as (cwd, env):
                run = checked(program.resolve(strict=True), mode, str(reopen_after), "--reopen",
                              cwd=cwd, launch_env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE if ordinary_pairs is not None else subprocess.DEVNULL,
                              timeout=reopen_after + 1260)
            intact()
            rows = idle_report.decode(run.stdout)
            result = idle_report.reopen_trial(rows, light=name == "light", seconds=reopen_after)
            if (mode == "--cycle-test") != (result.get("workspace_runs") == 2):
                raise ValueError("Unexpected ordinary workspace accounting")
            if ordinary_pairs is not None:
                width = ordinary_report.steps(run.stderr)
                if expected_steps is not None and width != expected_steps:
                    raise ValueError(f"Different self-test workloads first_width={expected_steps} width={width}")
                expected_steps = width
                print("Verified steps per page", width, flush=True)
            if result["metric"] != ("physical-footprint" if copy.name == MAC else "private-commit"):
                raise ValueError("Unexpected memory measure for the development host")
            trials[name] = rows
        return trials


def package(app: Path, archive: Path, debug: bool, source: str | None = None,
            reopen_after: int | None = None,
            ordinary_pairs: int | None = None) -> tuple[dict, str, dict[str, list[dict]]]:
    validate_wait(reopen_after)
    expected = inventory(app)
    check_binary(app, debug)
    smoke(app / PROGRAMS[app.name], debug, source)
    if inventory(app) != expected:
        raise ValueError("Program changed during launch verification")
    # Explicit regular files avoid copying arbitrary Finder metadata or extended
    # attributes. The ZIP writer records the Mac executable's Unix permission bits.
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as stream:
        for name in sorted(expected):
            stream.write(app.parent / name, name)
    digest = file_hash(archive)
    trials = verify_copy(archive, app, expected, debug, source, reopen_after, ordinary_pairs)
    if inventory(app) != expected or file_hash(archive) != digest:
        raise ValueError("Program changed while packaging")
    return expected, digest, trials


def confirm_delivery(app: Path, archive: Path, expected: dict, digest: str,
                     files: dict[Path, bytes], debug: bool) -> None:
    """Do not mint a fresh checksum for files changed since extraction."""
    folder = archive.parent
    evidence = folder / "reopen"
    names = {app, archive, folder / "SHA256SUMS"}
    counters = {p for p in files if p.parent == evidence}
    if counters:
        names.add(evidence)
        if evidence.is_symlink() or not evidence.is_dir() or set(evidence.iterdir()) != counters:
            raise ValueError("Evidence directory changed before delivery")
    if (folder.is_symlink() or set(folder.iterdir()) != names or inventory(app) != expected
            or archive.is_symlink() or not archive.is_file() or file_hash(archive) != digest):
        raise ValueError("Program or archive changed before delivery")
    for path, data in files.items():
        if (path.is_symlink() or not path.is_file() or path.stat().st_nlink != 1
                or path.stat().st_size != len(data) or path.read_bytes() != data):
            raise ValueError("Verified counters or checksum changed before delivery")
    check_binary(app, debug)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debug", action="store_true", help="use the debug profile for a fast local smoke build")
    parser.add_argument("--verify-only", action="store_true", help="exercise ZIP delivery in temporary storage, then discard")
    parser.add_argument("--reopen-after", type=int, metavar="SECONDS",
                        help="also test 30 hidden cycles, wait, then reopen once per mode on the unpacked program")
    parser.add_argument("--ordinary-pairs", type=int, metavar="N",
                        help="compare single-process and regular modes in alternating order, 60 s idle unless specified")
    args = parser.parse_args()
    if args.ordinary_pairs is not None:
        ordinary_report.schedule(args.ordinary_pairs)
        if args.reopen_after is None:
            args.reopen_after = 60
    validate_wait(args.reopen_after)
    if sys.platform not in {"darwin", "win32"}:
        raise ValueError("Build on macOS arm64 or Windows x64")
    details = checked("rustc", "-vV", cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8").stdout
    host = next((x.partition(": ")[2] for x in details.splitlines() if x.startswith("host: ")), None)
    apple = sys.platform == "darwin"
    if host != ("aarch64-apple-darwin" if apple else "x86_64-pc-windows-msvc"):
        raise ValueError("Unsupported development host")
    profile = "debug" if args.debug else "release"
    command = ["cargo", "build", "--locked", "--offline", "-p", "moteshift-desktop",
               "--message-format=json-render-diagnostics"]
    if not args.debug:
        command.append("--release")
    commit = None if args.verify_only else checkout()
    # A retained local build needs its own visible number too. Never give
    # it a revision label, nor force a new ID for disposable CI builds.
    source = None if args.verify_only else commit or "local-" + secrets.token_hex(6)
    result = checked(*command, cwd=ROOT, stdout=subprocess.PIPE, build_source=source)
    records = (json.loads(line) for line in result.stdout.splitlines())
    binaries = [Path(r["executable"]) for r in records
                if r.get("executable") and r.get("target", {}).get("name") == "moteshift-desktop"]
    if len(binaries) != 1 or not binaries[0].is_file() or binaries[0].is_symlink():
        raise ValueError("Expected one desktop executable")
    binary = binaries[0]
    name = "macos-arm64" if apple else "windows-x64"
    label = commit[:12] if commit else source or "check"
    base = None
    if not args.verify_only:
        base = ROOT / "outputs" / "builds" / name
        base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="mote-build-", dir=base) as directory:
        scratch = Path(directory)
        app = mac(scratch, binary, host) if apple else windows(scratch, binary, host)
        staged = scratch / "bundle"
        staged.mkdir()
        app = app.rename(staged / app.name)
        archive = staged / f"MoteShift-{name}-{label}.zip"
        final = None
        program = app / PROGRAMS[app.name]
        built = file_hash(program)
        if base is not None:
            stem = f"{label}-{profile}-{built[:10]}"
            if args.reopen_after is not None:
                # Separate experiments can share the same binary. Keep every pair.
                stem += f"-reopen-{args.reopen_after}s-{scratch.name.removeprefix('mote-build-')}"
            final = base / stem
            if final.exists() or final.is_symlink():
                raise ValueError(f"Already built. Kept the previous folder intact: {final}")
        expected, digest, trials = package(app, archive, args.debug, source, args.reopen_after, args.ordinary_pairs)
        if expected[program.relative_to(staged).as_posix()][1] != built:
            raise ValueError("Packaged program differs from the selected build")
        files = {staged / "SHA256SUMS": f"{digest}  {archive.name}\n".encode("utf-8")}
        report = None
        if args.reopen_after is not None:
            if args.ordinary_pairs is not None:
                report = ordinary_report.compare(trials, args.ordinary_pairs, args.reopen_after)
            else:
                report = idle_report.compare_reopens(trials["regular"], trials["light"], args.reopen_after)
            if base is not None:
                evidence = staged / "reopen"
                evidence.mkdir()
                for name in trials:
                    text = "".join(json.dumps(row, sort_keys=True, separators=(",", ":")) + "\n"
                                   for row in trials[name])
                    files[evidence / f"{name}.jsonl"] = text.encode("utf-8")
        for path, data in files.items():
            with path.open("xb") as output:
                output.write(data)
        if commit and checkout() != commit:
            raise ValueError("Source checkout changed during packaging. Build again from the intended revision.")
        confirm_delivery(app, archive, expected, digest, files, args.debug)
        if final is not None:
            if final.exists() or final.is_symlink():
                raise ValueError(f"Already built. Kept the previous folder intact: {final}")
            staged.rename(final)
        print(f"Verified {len(expected)} files, architecture and all launch checks after extraction.")
        if report:
            print("Hidden host cycles only:", json.dumps(report, sort_keys=True))
        if final is None:
            print("Temporary ZIP verified. No bundle saved or published.")
            return 0
        print(final / app.name)
        print(final / archive.name)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, TypeError, RecursionError, zipfile.BadZipFile, plistlib.InvalidFileException,
            subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
        sys.exit(f"STOP: {exc}")
