"""Create a local development VSIX with no package-manager or install step."""
from __future__ import annotations

import argparse
import hashlib
import io
import json
from pathlib import Path
import stat
import subprocess
import tempfile
import xml.etree.ElementTree as xml
import zipfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ("package.json", "extension.js", "controller.js", "target.js", "receiver.js", "README.md")
COMMANDS = {"moteshift." + v for v in ("prepare", "insert", "cancel", "undo")}
TYPES = "http://schemas.openxmlformats.org/package/2006/content-types"
VSIX = "http://schemas.microsoft.com/developer/vsx-schema/2011"


def metadata(package: bytes) -> dict[str, bytes]:
    """Only package the reviewed local receiver. Never include install hooks."""
    info = json.loads(package)
    if (info.get("name") != "moteshift-editor" or info.get("publisher") != "moteshift-local"
            or info.get("version") != "0.0.0" or info.get("private") is not True
            or info.get("license") != "UNLICENSED" or info.get("extensionKind") != ["ui"]
            or info.get("main") != "./extension.js" or info.get("engines") != {"vscode": "^1.95.0"}
            or set(info) != {"name", "publisher", "version", "private", "license", "main", "engines",
                             "extensionKind", "categories", "displayName", "description", "capabilities",
                             "contributes"}):
        raise ValueError("unexpected extension identity, host or entry point")
    if info["capabilities"] != {k: {"supported": False} for k in ("untrustedWorkspaces", "virtualWorkspaces")}:
        raise ValueError("unreviewed workspace permission")
    additions = info["contributes"]
    if (set(additions) != {"commands", "menus"} or len(additions["commands"]) != len(COMMANDS)
            or {item.get("command") for item in additions["commands"]} != COMMANDS
            or set(additions["menus"]) != {"editor/context"}
            or [i.get("command") for i in additions["menus"]["editor/context"]] != ["moteshift.prepare"]):
        raise ValueError("unexpected commands or automatic triggers")
    manifest = xml.Element("PackageManifest", Version="2.0.0", xmlns=VSIX)
    meta = xml.SubElement(manifest, "Metadata")
    xml.SubElement(meta, "Identity", Id=info["name"], Publisher=info["publisher"],
                   Language="zh-CN", Version=info["version"])
    xml.SubElement(meta, "DisplayName").text = info["displayName"]
    xml.SubElement(meta, "Description").text = info["description"]
    xml.SubElement(meta, "Categories").text = "Other"
    xml.SubElement(meta, "GalleryFlags").text = "Preview"
    props = xml.SubElement(meta, "Properties")
    xml.SubElement(props, "Property", Id="Microsoft.VisualStudio.Code.Engine", Value=info["engines"]["vscode"])
    xml.SubElement(props, "Property", Id="Microsoft.VisualStudio.Code.ExtensionKind", Value="ui")
    installation = xml.SubElement(manifest, "Installation")
    xml.SubElement(installation, "InstallationTarget", Id="Microsoft.VisualStudio.Code")
    xml.SubElement(manifest, "Dependencies")
    assets = xml.SubElement(manifest, "Assets")
    for kind, name in (("Microsoft.VisualStudio.Code.Manifest", "package.json"),
                       ("Microsoft.VisualStudio.Services.Content.Details", "README.md")):
        xml.SubElement(assets, "Asset", Type=kind, Path="extension/" + name, Addressable="true")
    types = xml.Element("Types", xmlns=TYPES)
    for ext, mime in (("json", "application/json"), ("js", "application/javascript"),
                      ("md", "text/markdown"), ("vsixmanifest", "text/xml")):
        xml.SubElement(types, "Default", Extension=ext, ContentType=mime)
    return {name: xml.tostring(tree, encoding="utf-8", xml_declaration=True)
            for name, tree in (("[Content_Types].xml", types), ("extension.vsixmanifest", manifest))}


def files(source: Path) -> dict[str, bytes]:
    if source.is_symlink() or not source.is_dir():
        raise ValueError("expected ordinary source directory")
    result = {}
    for name in FILES:
        item = source / name
        if item.is_symlink() or not item.is_file() or not 0 < item.stat().st_size <= 1024 * 1024:
            raise ValueError("unexpected extension source")
        data = item.read_bytes()
        data.decode("utf-8")
        if b"\x00" in data:
            raise ValueError("binary extension source")
        result["extension/" + name] = data
    result.update(metadata(result["extension/package.json"]))
    return result


def package(entries: dict[str, bytes]) -> bytes:
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w") as dst:
        for name in sorted(entries):
            entry = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            entry.create_system = 3
            entry.external_attr = (stat.S_IFREG | 0o644) << 16
            dst.writestr(entry, entries[name], compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    return output.getvalue()


def verify(raw: bytes, entries: dict[str, bytes]) -> None:
    """Only for locally generated archives. Never install or execute one."""
    with zipfile.ZipFile(io.BytesIO(raw)) as src:
        if sorted(src.namelist()) != sorted(entries):
            raise ValueError("unexpected archive members")
        for item in src.infolist():
            expected = entries[item.filename]
            if (not stat.S_ISREG(item.external_attr >> 16) or item.file_size != len(expected)
                    or src.read(item) != expected):
                raise ValueError("archive differs from reviewed source")
        manifest = xml.fromstring(src.read("extension.vsixmanifest"))
        for asset in manifest.iter("{" + VSIX + "}Asset"):
            if asset.get("Path") not in entries:
                raise ValueError("missing extension asset")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    entries = files(ROOT / "apps" / "vscode")
    raw = package(entries)
    verify(raw, entries)
    if args.verify_only:
        print("Verified eight local VSIX entries. No installation or publication.")
        return
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT):
        raise ValueError("use a clean checkout for a retained development build")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    base = ROOT / "outputs" / "builds" / "vscode"
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix=revision[:12] + "-", dir=base))
    target = out / ("moteshift-editor-" + revision[:12] + ".vsix")
    target.write_bytes(raw)
    verify(target.read_bytes(), entries)
    (out / "SHA256SUMS").write_text(hashlib.sha256(raw).hexdigest() + "  " + target.name + "\n",
                                   encoding="utf-8")
    print(target)


if __name__ == "__main__":
    main()
