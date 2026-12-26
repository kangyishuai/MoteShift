"""Local Git fixtures. No network, real identities, hooks or pushes."""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools import history, project_checks

ZERO = "0" * 40


def ref(new: str, old: str = ZERO, name: str = "topic") -> str:
    return f"refs/heads/{name} {new} refs/heads/{name} {old}\n"


class HistoryTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.repo = Path(folder.name)
        # The outer repository may be invoking these tests from a Git hook.
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        for change in (patch.dict(os.environ, env, clear=True), patch.object(project_checks, "ROOT", self.repo)):
            change.start()
            self.addCleanup(change.stop)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.invalid")
        self.base = self.commit("baseline", "public\n")

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo).decode().strip()

    def commit(self, message, content, filename="test.txt"):
        path = self.repo / filename
        path.parent.mkdir(parents=True, exist_ok=True)
        if content is None:
            path.unlink()
        else:
            path.write_bytes(content.encode())
        self.git("add", "-A")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def test_hidden_intermediate_commit_and_unchecked_branch(self):
        self.git("switch", "-qc", "topic")
        private = "/" + "Users" + "/example/synthetic\n"
        self.commit("sample", private, "later-deleted.txt")
        tip = self.commit("remove", None, "later-deleted.txt")
        self.git("switch", "-q", "main")
        self.assertFalse((self.repo / "later-deleted.txt").exists())
        for records in ([ref(tip)], [ref(tip, self.base)], [ref(self.base, name="main"), ref(tip)]):
            with self.subTest(records=records), self.assertRaisesRegex(ValueError, "private data") as error:
                history.scan(history.push_ranges(records))
            self.assertNotIn("synthetic", str(error.exception))

    def test_safe_history_deletion_and_unknown_remote_base(self):
        tip = self.commit("next", "second\n")
        self.assertEqual(history.scan(history.push_ranges([ref(tip, self.base)])), 1)
        self.assertEqual(history.scan(history.push_ranges([ref(tip), ref(tip, "a" * 40)])), 2)
        self.assertEqual(history.scan(history.push_ranges([ref(ZERO, tip)])), 0)

    def test_blocked_path_even_if_blob_seen_before(self):
        tip = self.commit("repeat", "public\n", "outputs/test.txt")
        with self.assertRaisesRegex(ValueError, "unsafe entry"):
            history.scan(history.push_ranges([ref(tip)]))

    def test_staged_scan_uses_the_index_and_each_original_path(self):
        text = "样本文字\n".encode()
        (self.repo / "test.txt").write_bytes(text)
        (self.repo / "second.txt").write_bytes(text)
        self.git("add", "test.txt", "second.txt")
        (self.repo / "test.txt").write_bytes(b"unstaged\n")
        (self.repo / "untracked.txt").write_bytes(b"ignore\n")
        values, errors = project_checks.load_files(staged=True)
        self.assertEqual(errors, [])
        self.assertEqual(values, {"test.txt": text.decode(), "second.txt": text.decode()})
        working, errors = project_checks.load_files(staged=False)
        self.assertEqual(working, {"test.txt": "unstaged\n", "second.txt": text.decode()})
        self.assertEqual(errors, [])
        (self.repo / "test.txt").write_bytes(b"binary\0example")
        self.git("add", "test.txt")
        (self.repo / "test.txt").write_bytes(text)
        values, errors = project_checks.load_files(staged=True)
        self.assertEqual(values["second.txt"], text.decode())
        self.assertTrue(any("binary" in issue for issue in errors))
        self.assertEqual(project_checks.load_files(staged=False)[1], [])

    def test_staged_index_does_not_fall_back_to_disk_if_git_cannot_supply_a_blob(self):
        missing = "b" * len(self.base)
        self.git("update-index", "--add", "--cacheinfo", f"100644,{missing},test.txt")
        with self.assertRaisesRegex(ValueError, "Git object header"):
            project_checks.load_files(staged=True)
        self.assertEqual((self.repo / "test.txt").read_bytes(), b"public\n")

    def test_inspect_commit_message_and_tag_text(self):
        marker = "/" + "home" + "/example/sample"
        tip = self.commit(marker, "ordinary\n")
        with self.assertRaisesRegex(ValueError, "private data in commit"):
            history.scan(history.push_ranges([ref(tip)]))
        self.git("tag", "-a", "fixture", "-m", marker, self.base)
        with self.assertRaisesRegex(ValueError, "private data in tag"):
            history.push_ranges([ref(self.git("rev-parse", "refs/tags/fixture"))])

    def test_reject_malformed_ref_and_non_commit_data(self):
        blob = self.git("rev-parse", "HEAD:test.txt")
        for record in ("wrong fields", ref("--all"), ref(blob)):
            with self.subTest(record=record), self.assertRaises(ValueError):
                history.push_ranges([record])


if __name__ == "__main__":
    unittest.main()
