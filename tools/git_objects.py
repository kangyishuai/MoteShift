"""One request and one exact Git object at a time. Nothing persists across checks."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor, TimeoutError as ReadTimeout
from contextlib import contextmanager
import os
from pathlib import Path
import re
import subprocess
from typing import BinaryIO, Callable, Iterator

OID = re.compile(r"(?:[a-f0-9]{40}|[a-f0-9]{64})")
MAX_BLOB = 1024 * 1024
READ_SECONDS = 30
ReadObject = Callable[[str, str], bytes]


def read_one(writer: BinaryIO, reader: BinaryIO, kind: str, oid: str) -> bytes:
    if kind not in ("commit", "blob") or not OID.fullmatch(oid):
        raise ValueError("Invalid Git object request")
    request = oid.encode("ascii") + b"\n"
    if writer.write(request) != len(request):
        raise ValueError("Incomplete Git object request")
    writer.flush()
    # --batch has a binary body, not line-delimited content. A missing or
    # ambiguous result, a different ID, and a different kind all stop the scan.
    header = reader.readline(128)
    prefix = f"{oid} {kind} ".encode("ascii")
    size = header[len(prefix):]
    if not header.startswith(prefix) or not re.fullmatch(rb"(0|[1-9][0-9]{0,17})\n", size):
        raise ValueError("Missing or unexpected Git object header")
    count = int(size)
    if kind == "blob" and count > MAX_BLOB:
        raise ValueError("Git file over 1 MiB, review packaging first")
    chunks = []
    while count:
        chunk = reader.read(min(count, MAX_BLOB))
        if not chunk:
            raise ValueError("Incomplete Git object")
        count -= len(chunk)
        chunks.append(chunk)
    if reader.read(1) != b"\n":
        raise ValueError("Invalid Git object terminator")
    return b"".join(chunks)


@contextmanager
def batch(root: Path) -> Iterator[ReadObject]:
    """Keep a single local Git reader, with no filters, replacements or shell."""
    command = ["git", "--no-replace-objects", "cat-file", "--batch"]
    with ThreadPoolExecutor(max_workers=1) as io, subprocess.Popen(
            command, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env={**os.environ, "GIT_NO_LAZY_FETCH": "1"}) as proc:
        try:
            writer, reader = proc.stdin, proc.stdout
            if writer is None or reader is None:
                raise ValueError("Cannot open Git object streams")
            # A peer can stall on an incomplete header or body. Bound each
            # exchange rather than limiting the size of the full history.
            def request(kind: str, oid: str) -> bytes:
                try:
                    return io.submit(read_one, writer, reader, kind, oid).result(timeout=READ_SECONDS)
                except ReadTimeout:
                    raise ValueError("Git object read timed out") from None

            yield request
            writer.close()
            if proc.wait(timeout=15) != 0 or reader.read(1):
                raise ValueError("Unexpected output or unsuccessful Git object reader")
        finally:
            # In particular, do not wait for a writer blocked on a rejected
            # oversized object, or leave it alive after a policy failure.
            if proc.poll() is None:
                proc.kill()
