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
