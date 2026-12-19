"""Release preflight is a packaging check, not proof of authenticity or sign-off."""

import copy
import tempfile
import unittest
from pathlib import Path

from tools.release import CHECKS, file_hash, validate


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name)
        self.head = "a" * 40
        self.version = "1.2.3-rc.1"
        self.data = {"version": self.version, "commit": self.head, "artifacts": {}}
        for target, extension in (("macos-arm64", "dmg"), ("windows-x64", "msix")):
            path = self.base / f"MoteShift-{self.version}-{target}.{extension}"
            path.write_bytes(b"synthetic test fixture")
            self.data["artifacts"][target] = {
                "name": path.name,
                "sha256": file_hash(path),
                "evidence": {key: "EV-20261219-DEMO" for key in CHECKS},
            }

    def test_rehearsal(self):
        validate(self.data, self.base, self.version, self.head)

    def test_preparation_cannot_release(self):
        self.data["version"] = "0.0.0"
        with self.assertRaisesRegex(ValueError, "preparation"):
            validate(self.data, self.base, "0.0.0", self.head)

    def test_modified_artifact(self):
        path = self.base / self.data["artifacts"]["windows-x64"]["name"]
        path.write_bytes(b"replaced after signing")
        with self.assertRaisesRegex(ValueError, "mismatched"):
            validate(self.data, self.base, self.version, self.head)

    def test_reject_incomplete_evidence(self):
        for change in ("missing-platform", "missing-label", "fake-label", "path", "commit"):
            obj = copy.deepcopy(self.data)
            artifact = obj["artifacts"]["macos-arm64"]
            if change == "missing-platform":
                del obj["artifacts"]["windows-x64"]
            elif change == "missing-label":
                del artifact["evidence"]["rollback"]
            elif change == "fake-label":
                artifact["evidence"]["signature"] = "passed"
            elif change == "path":
                artifact["name"] = "../elsewhere.dmg"
            else:
                obj["commit"] = "b" * 40
            with self.assertRaises(ValueError, msg=change):
                validate(obj, self.base, self.version, self.head)


if __name__ == "__main__":
    unittest.main()
