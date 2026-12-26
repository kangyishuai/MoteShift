"""Check the exact commits being shared, including files deleted again before push."""

from __future__ import annotations

import os
import shutil
import subprocess
from typing import Iterable

if __package__:
    from . import project_checks as checks
    from .git_objects import MAX_BLOB, OID, ReadObject, batch
else:
    import project_checks as checks
    from git_objects import MAX_BLOB, OID, ReadObject, batch


def git(*args: str) -> bytes:
    return checks.git("--no-replace-objects", *args)


def commit_target(oid: str) -> str:
    """Also inspect annotated tags. Reject non-commit payloads."""
    while True:
        kind = git("cat-file", "-t", oid).strip()
        if kind == b"commit":
            return oid
        if kind != b"tag":
            raise ValueError("only history ending in a commit is supported")
        tag = git("cat-file", "tag", oid).decode("utf-8")
        if checks.SENSITIVE.search(tag):
            raise ValueError("possible private data in tag (value withheld)")
        oid = tag.splitlines()[0].removeprefix("object ")
        if not OID.fullmatch(oid):
            raise ValueError("invalid tag target")


def push_ranges(lines: Iterable[str]) -> list[str]:
    ranges = []
    for line in lines:
        fields = line.split()
        if len(fields) != 4:
            raise ValueError("malformed Git pre-push record")
        _, new, remote, old = fields
        if not OID.fullmatch(new) or not OID.fullmatch(old) or len(new) != len(old):
            raise ValueError("invalid Git object ID")
        if not new.strip("0"):
            continue  # A ref deletion introduces no objects.
        if checks.SENSITIVE.search(remote):
            raise ValueError("possible private data in destination ref (value withheld)")
        tip = commit_target(new)
        # A new branch or a remote base absent from this clone needs the full reachable history.
        if old.strip("0") and subprocess.run(
            ["git", "--no-replace-objects", "rev-parse", "--verify", "--quiet", old + "^{commit}"],
            cwd=checks.ROOT, stdout=subprocess.DEVNULL,
        ).returncode == 0:
            ranges.append(f"{old}..{tip}")
        else:
            ranges.append(tip)
    return ranges


def scan(ranges: list[str]) -> int:
    if not ranges:
        return 0
    if git("rev-parse", "--is-shallow-repository").strip() != b"false":
        raise ValueError("history scan needs a full clone")
    commits = set()
    for span in ranges:
        commits.update(git("rev-list", span, "--").decode().splitlines())
    with batch(checks.ROOT) as read:
        return inspect_commits(commits, read)


def inspect_commits(commits: set[str], read: ReadObject) -> int:
    blobs = set()
    for commit in sorted(commits):
        if checks.SENSITIVE.search(read("commit", commit).decode("utf-8")):
            raise ValueError(f"{commit[:12]}: possible private data in commit (value withheld)")
        for row in git("ls-tree", "--full-tree", "-rlz", commit).split(b"\0"):
            if not row:
                continue
            metadata, path = row.split(b"\t", 1)
            mode, kind, oid, size = metadata.decode().split()
            name = path.decode("utf-8")
            if (kind != "blob" or mode not in {"100644", "100755"}
                    or checks.blocked_path(name) or int(size) > MAX_BLOB):
                raise ValueError(f"{commit[:12]}: unsafe entry (path withheld)")
            if oid not in blobs:
                errors: list[str] = []
                checks.inspect_blob(name, read("blob", oid), errors)
                if errors:
                    raise ValueError(f"{commit[:12]}: {errors[0]}")
                blobs.add(oid)
    return len(commits)


def check(lines: Iterable[str] | None = None) -> None:
    ranges = [git("rev-parse", "--verify", "HEAD^{commit}").decode().strip()] if lines is None else push_ranges(lines)
    print(f"Checked {scan(ranges)} commit(s) for private paths, metadata and file content.", flush=True)
    if not ranges or os.environ.get("CI"):
        return  # CI uses the separately pinned scanner in tools/ci-audit.sh.
    local = checks.ROOT / "local" / "tools" / "checks" / "gitleaks"
    scanner = str(local) if local.is_file() else shutil.which("gitleaks")
    if not scanner:
        print("Gitleaks unavailable locally. Run the additional secret scan before sharing.", flush=True)
        return
    for span in sorted(set(ranges)):
        subprocess.run(
            [scanner, "git", "--redact", "--no-banner", "--ignore-gitleaks-allow", f"--log-opts={span}", "."],
            cwd=checks.ROOT, check=True, env={**os.environ, "GIT_NO_REPLACE_OBJECTS": "1"},
        )
