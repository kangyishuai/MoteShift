"""Synthetic archives only. Never fetch or execute a runtime here."""
import hashlib
import io
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock

from tools import ci_node


class CiNodeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.archive = self.root / "fixture.tar.xz"
        self.entry = f"{ci_node.STEM}/bin/node"

    def make(self, kinds):
        with tarfile.open(self.archive, "w:xz") as bundle:
            for kind in kinds:
                item = tarfile.TarInfo(self.entry)
                item.type = kind
                item.mode = 0o777
                item.linkname = "wrong" if kind != tarfile.REGTYPE else ""
                item.size = 7 if kind == tarfile.REGTYPE else 0
                bundle.addfile(item, io.BytesIO(b"example"))
            item = tarfile.TarInfo("../not-selected")
            item.size = 1
            bundle.addfile(item, io.BytesIO(b"x"))
        return hashlib.sha256(self.archive.read_bytes()).hexdigest()

    def test_pinned_member_only_and_private_mode(self):
        digest = self.make([tarfile.REGTYPE])
        folder = ci_node.stage(self.archive, self.root, digest)
        self.assertEqual(folder.parent, self.root)
        self.assertEqual(list(folder.iterdir()), [folder / "node"])
        self.assertEqual((folder / "node").read_bytes(), b"example")
        self.assertFalse((self.root / "not-selected").exists())
        if os.name == "posix":
            self.assertEqual(folder.stat().st_mode & 0o077, 0)
            self.assertEqual((folder / "node").stat().st_mode & 0o777, 0o500)

    def test_rejects_tamper_before_extraction_and_does_not_follow_links(self):
        digest = self.make([tarfile.REGTYPE])
        self.archive.write_bytes(self.archive.read_bytes() + b"x")
        with self.assertRaisesRegex(ValueError, "digest"), mock.patch.object(tarfile, "open") as untrusted:
            ci_node.stage(self.archive, self.root, digest)
        untrusted.assert_not_called()
        for kinds in ([], [tarfile.SYMTYPE], [tarfile.LNKTYPE], [tarfile.REGTYPE] * 2):
            with self.subTest(kinds=kinds), self.assertRaisesRegex(ValueError, "ambiguous"):
                ci_node.stage(self.archive, self.root, self.make(kinds))
        self.assertEqual(list(self.root.iterdir()), [self.archive])

    def test_never_registers_a_local_install_or_unchecked_path(self):
        with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "false"}), self.assertRaises(SystemExit):
            ci_node.main()
        text = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        source = f"https://nodejs.org/dist/v{ci_node.VERSION}/{ci_node.STEM}.tar.xz"
        self.assertIn(source, text)
        self.assertLess(text.index(source), text.index("python -B tools/ci_node.py"))
        self.assertLess(text.index("python -B tools/ci_node.py"), text.index("python -B tools/dev.py doctor"))
        self.assertRegex(ci_node.DIGEST, r"^[a-f0-9]{64}$")
