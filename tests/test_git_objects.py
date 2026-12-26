"""The faster checks must inspect the same bytes and stop on any partial reply."""

import io
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import MagicMock, patch

from tools import git_objects as objects


class GitObjects(unittest.TestCase):
    oid = "1" * 40

    def test_distinct_binary_bodies_and_object_id_formats(self):
        for oid in [self.oid, "a" * 64]:
            raw = oid.encode()
            data = "样本\n".encode() + b"\0\n"
            replies = io.BytesIO(raw + b" blob " + str(len(data)).encode() + b"\n" + data + b"\n"
                                 + raw + b" commit 3\n0\n1\n" + raw + b" blob 0\n\n")
            requests = io.BytesIO()
            for kind, body in [("blob", data), ("commit", b"0\n1"), ("blob", b"")]:
                self.assertEqual(objects.read_one(requests, replies, kind, oid), body)
            self.assertFalse(replies.read())
            self.assertEqual(requests.getvalue(), (raw + b"\n") * 3)

    def test_malformed_or_incomplete_replies_do_not_echo_input(self):
        for raw in [b"", b" missing\n", b" commit 1\nx\n", b" blob 1\nx", b" blob 1\nxy\n",
                    b" blob 2\nx", b" blob 2\n", b" blob 01\nx\n", b" blob -1\n", b" blob +1\nx\n",
                    b" blob 0 \n\n", b" blob 1\r\nx\n", b" blob 99999999999999999999\n",
                    b" blob 1048577\n", b" blob 3\nabc!", b" blob sample-do-not-print\n"]:
            with self.subTest(reply=raw), self.assertRaises(ValueError) as error:
                objects.read_one(io.BytesIO(), io.BytesIO(self.oid.encode() + raw), "blob", self.oid)
            self.assertNotIn("sample-do-not-print", str(error.exception))
        with self.assertRaises(ValueError):
            objects.read_one(io.BytesIO(), io.BytesIO(b"2"*40 + b" blob 1\nx\n"), "blob", self.oid)

    def test_only_exact_ids_and_two_known_kinds_can_enter_the_pipe(self):
        for kind, value in [("tag", self.oid), ("tree", self.oid), ("blob", "HEAD"),
                            ("commit", self.oid + "\n"), ("blob", self.oid[:12]), ("blob", self.oid+" ")]:
            stream = io.BytesIO()
            with self.assertRaises(ValueError):
                objects.read_one(stream, io.BytesIO(), kind, value)
            self.assertEqual(stream.getvalue(), b"")

    def test_blob_limit_rejects_before_reading_the_body(self):
        limit = 1024 * 1024
        self.assertEqual(objects.MAX_BLOB, limit)
        for count in [limit, limit+1]:
            header = f"{self.oid} blob {count}\n".encode()
            reader = io.BytesIO(header + b"x"*count + b"\n")
            if count > limit:
                with self.assertRaisesRegex(ValueError, "1 MiB"):
                    objects.read_one(io.BytesIO(), reader, "blob", self.oid)
                self.assertEqual(reader.tell(), len(header))
            else:
                self.assertEqual(len(objects.read_one(io.BytesIO(), reader, "blob", self.oid)), count)

    def test_stalled_body_times_out_even_with_stdout_still_open(self):
        # A local fake Git returns a valid header and only one byte, then
        # pauses with its output pipe open. No real Git inputs are involved.
        script = ("import sys,time\n"
                  "oid=sys.stdin.buffer.readline().strip()\n"
                  "sys.stdout.buffer.write(oid+b' blob 9\\na')\n"
                  "sys.stdout.buffer.flush()\n"
                  "time.sleep(3)\n")
        child = subprocess.Popen([sys.executable, "-I", "-B", "-c", script],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        with child, patch.object(objects.subprocess, "Popen", return_value=child), \
                patch.object(objects, "READ_SECONDS", 0.3), \
                self.assertRaisesRegex(ValueError, "timed out"):
            with objects.batch(Path(".")) as read:
                read("blob", self.oid)
        self.assertIsNotNone(child.poll())

    def test_early_stop_reaps_reader_and_never_accepts_extra_output(self):
        for mode in ("normal", "extra", "failed", "early", "wrong"):
            with self.subTest(mode=mode), patch.object(objects.subprocess, "Popen") as start:
                child = MagicMock()
                child.stdin = io.BytesIO()
                child.stdout = io.BytesIO((b"2"*40 if mode == "wrong" else self.oid.encode())
                                          + b" blob 1\nx\n" + (b"more" if mode == "extra" else b""))
                child.wait.return_value = int(mode == "failed")
                child.poll.return_value = None if mode in ("early", "wrong") else child.wait.return_value
                start.return_value.__enter__.return_value = child

                def attempt():
                    with objects.batch(Path(".")) as read:
                        self.assertEqual(read("blob", self.oid), b"x")
                        if mode == "early":
                            raise ValueError("policy rejected")

                if mode == "normal":
                    attempt()
                else:
                    with self.assertRaises(ValueError):
                        attempt()
                self.assertEqual(start.call_args.args[0], ["git", "--no-replace-objects", "cat-file", "--batch"])
                self.assertEqual(start.call_args.kwargs["env"]["GIT_NO_LAZY_FETCH"], "1")
                self.assertEqual(child.kill.call_count, int(mode in ("early", "wrong")))
                self.assertTrue(start.return_value.__exit__.called)
