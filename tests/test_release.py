"""Release preflight is a packaging check, not proof of authenticity or sign-off."""

import copy
import json
import tempfile
import unittest
from pathlib import Path

from tools.release import CHECKS, file_hash, unique_keys, validate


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
                "evidence": {key: f"EV-20261219-{target.upper()}-{key.upper()}" for key in CHECKS},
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

    def test_empty_artifact_even_with_updated_hash(self):
        artifact = self.data["artifacts"]["macos-arm64"]
        path = self.base / artifact["name"]
        path.write_bytes(b"")
        artifact["sha256"] = file_hash(path)
        with self.assertRaisesRegex(ValueError, "empty"):
            validate(self.data, self.base, self.version, self.head)

    def test_invalid_version_before_package_check(self):
        for value in ("0.0.0-rc.1", "01.2.3", "1.2.3-rc.01", "1.2.3+local", "１.2.3", "1.2"):
            with self.subTest(version=value), self.assertRaisesRegex(ValueError, "preparation version"):
                validate(self.data, self.base, value, self.head)

    def test_duplicate_manifest_key(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            json.loads('{"artifacts":{"signature":1,"signature":2}}', object_pairs_hook=unique_keys)

    def test_reject_reused_or_impossible_evidence(self):
        data = self.data["artifacts"]
        for ref in (data["windows-x64"]["evidence"]["hardware"], "EV-20260230-MAC", "EV-20261219----"):
            with self.subTest(reference=ref), self.assertRaisesRegex(ValueError, "evidence"):
                data["macos-arm64"]["evidence"]["privacy"] = ref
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
