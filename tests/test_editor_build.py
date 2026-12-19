"""Offline packaging contracts for the separate local editor adapter."""
import io
import json
from pathlib import Path
import stat
import tempfile
import unittest
import warnings
import zipfile
import xml.etree.ElementTree as xml

from tools import build_editor as editor


class EditorBuildTest(unittest.TestCase):
    def setUp(self):
        self.entries = editor.files(editor.ROOT / "apps" / "vscode")

    def test_package_is_reproducible_and_has_only_reviewed_ordinary_files(self):
        raw = editor.package(self.entries)
        self.assertEqual(raw, editor.package(dict(reversed(list(self.entries.items())))))
        editor.verify(raw, self.entries)
        with zipfile.ZipFile(io.BytesIO(raw)) as bundle:
            self.assertEqual(len(bundle.namelist()), 8)
            manifest = xml.fromstring(bundle.read("extension.vsixmanifest"))
            ns = "{" + editor.VSIX + "}"
            self.assertEqual(manifest.tag, ns + "PackageManifest")
            self.assertEqual(manifest.find(".//" + ns + "Identity").get("Id"), "moteshift-editor")
            self.assertEqual(manifest.find(".//" + ns + "InstallationTarget").get("Id"),
                             "Microsoft.VisualStudio.Code")
            types = xml.fromstring(bundle.read("[Content_Types].xml"))
            self.assertEqual({child.get("Extension") for child in types},
                             {"json", "js", "md", "vsixmanifest"})

    def test_unreviewed_activation_and_capabilities_fail_with_closed_defaults(self):
        for item in ("scripts", "dependencies", "browser", "activationEvents", "capabilities",
                     "extensionKind", "main", "publisher", "extra-command", "menu"):
            with self.subTest(item=item):
                p = json.loads(self.entries["extension/package.json"])
                if item == "extra-command":
                    p["contributes"]["commands"].append({"command": "test.unrelated"})
                elif item == "menu":
                    p["contributes"]["menus"]["extra"] = []
                else:
                    p[item] = "unexpected"
                with self.assertRaises(ValueError):
                    editor.metadata(json.dumps(p).encode())

    def test_path_duplicates_symlinks_and_modified_members_do_not_pass(self):
        path = "extension/receiver.js"
        for case in ("missing", "extra", "tamper", "duplicate", "symlink"):
            with self.subTest(case=case):
                entries = dict(self.entries)
                if case in ("missing", "symlink"):
                    del entries[path]
                if case == "extra":
                    entries["extension/extra.js"] = b"sample"
                if case == "tamper":
                    entries[path] += b"\n"
                raw = io.BytesIO(editor.package(entries))
                if case in ("duplicate", "symlink"):
                    with warnings.catch_warnings(), zipfile.ZipFile(raw, "a") as bundle:
                        warnings.simplefilter("ignore", UserWarning)
                        info = zipfile.ZipInfo(path)
                        info.external_attr = ((stat.S_IFLNK if case == "symlink" else stat.S_IFREG) | 0o644) << 16
                        bundle.writestr(info, self.entries[path])
                with self.assertRaises(ValueError):
                    editor.verify(raw.getvalue(), self.entries)

    def test_no_selected_root_scan_or_private_extras(self):
        with tempfile.TemporaryDirectory() as raw:
            src = Path(raw)
            for name in editor.FILES:
                (src / name).write_bytes(self.entries["extension/" + name])
            (src / "ignored.txt").write_text("synthetic", encoding="utf-8")
            self.assertEqual(editor.files(src), self.entries)
            (src / "extension.js").write_bytes(b"\x00")
            with self.assertRaises(ValueError):
                editor.files(src)
            (src / "extension.js").unlink()
            with self.assertRaises(ValueError):
                editor.files(src)
