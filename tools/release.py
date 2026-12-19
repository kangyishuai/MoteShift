"""Check release evidence and package bytes locally. Never publish or sign."""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
import zipfile
from datetime import date
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
CHECKS = {"hardware", "upgrade", "rollback", "privacy", "signature", "permissions"}
FORMATS = {"macos-arm64": {".dmg", ".pkg"}, "windows-x64": {".msix", ".msi", ".exe"}}
NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-(?:alpha|beta|rc)\.{NUMBER})?")


def check_version(version: str) -> None:
    if not VERSION.fullmatch(version) or version.partition("-")[0] == "0.0.0":
        raise ValueError("invalid or preparation version (0.0.0): no release build")


def unique_keys(pairs: list[tuple[str, object]]) -> dict:
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate manifest fields")
    return result


def verify_archive() -> int:
    """Rehearse a source-only export of HEAD without touching the user's outputs."""
    with TemporaryDirectory() as temp:
        bundle = Path(temp) / "source.zip"
        subprocess.run(
            ["git", "archive", "--format=zip", "-o", str(bundle), "HEAD"], cwd=ROOT, check=True
        )
        paths = subprocess.check_output(["git", "ls-tree", "-rz", "--name-only", "HEAD"], cwd=ROOT)
        expected = set(paths.decode().strip("\0").split("\0"))
        with zipfile.ZipFile(bundle) as archive:
            names = [i.filename for i in archive.infolist() if not i.is_dir()]
            if len(names) != len(expected) or set(names) != expected or archive.testzip():
                raise ValueError("source export differs from HEAD")
            return len(names)


def file_hash(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def validate(data: dict, base: Path, version: str, head: str) -> None:
    check_version(version)
    if not isinstance(data, dict) or set(data) != {"version", "commit", "artifacts"}:
        raise ValueError("expected version, commit and artifacts")
    if data["version"] != version or data["commit"] != head or not re.fullmatch("[a-f0-9]{40}", head):
        raise ValueError("version or source revision mismatch")
    if not isinstance(data["artifacts"], dict) or set(data["artifacts"]) != set(FORMATS):
        raise ValueError("need both target platforms")
    references = set()
    for target, extensions in FORMATS.items():
        row = data["artifacts"][target]
        if not isinstance(row, dict) or set(row) != {"name", "sha256", "evidence"}:
            raise ValueError(f"{target}: incorrect artifact fields")
        name = row["name"]
        if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", name):
            raise ValueError(f"{target}: unsafe artifact name")
        path = base / name
        if path.suffix not in extensions or path.stem != f"MoteShift-{version}-{target}":
            raise ValueError(f"{target}: unexpected artifact name")
        if path.is_symlink() or not path.is_file() or not path.stat().st_size or file_hash(path) != row["sha256"]:
            raise ValueError(f"{target}: missing, empty or mismatched package")
        evidence = row["evidence"]
        if not isinstance(evidence, dict) or set(evidence) != CHECKS:
            raise ValueError(f"{target}: missing evidence")
        for key, ref in evidence.items():
            if not isinstance(ref, str) or not re.fullmatch(r"EV-[0-9]{8}-[A-Z0-9][A-Z0-9-]{1,46}[A-Z0-9]", ref):
                raise ValueError(f"{target}: invalid evidence reference for {key}")
            try:
                date(int(ref[3:7]), int(ref[7:9]), int(ref[9:11]))
            except ValueError as exc:
                raise ValueError(f"{target}: invalid evidence date for {key}") from exc
            if ref in references:
                raise ValueError(f"{target}: reused evidence reference for {key}")
            references.add(ref)


def preflight(manifest: Path | None) -> None:
    config = (ROOT / "Cargo.toml").read_text(encoding="utf-8").partition("[workspace.package]")[2].split("[")[0]
    match = re.search(r'^version\s*=\s*"([^"]+)"', config, re.M)
    if match is None:
        raise ValueError("missing workspace version")
    check_version(match[1])
    if manifest is None or manifest.is_symlink() or not manifest.is_file():
        raise ValueError("provide a local manifest with independently verified evidence")
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT):
        raise ValueError("dirty tree")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT).decode().strip()
    data = json.loads(manifest.read_text(encoding="utf-8"), object_pairs_hook=unique_keys)
    validate(data, manifest.resolve().parent, match[1], head)
