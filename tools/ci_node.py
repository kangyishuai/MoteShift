"""Extract only the pinned Node executable into a private CI job directory."""
from __future__ import annotations

import hashlib
import os
import platform
import shutil
import sys
import tarfile
import tempfile
from pathlib import Path

VERSION = "24.22.3"
STEM = f"node-v{VERSION}-linux-x64"
DIGEST = "4f2b175a6d53a5c617a80dba2676238a0688cef28c6da4eba35c7d844e66fcfb"


def stage(archive: Path, parent: Path, digest: str) -> Path:
    """Verify the complete archive before parsing it. Never trust archive paths or modes."""
    with archive.open("rb") as stream:
        actual = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            actual.update(chunk)
        if actual.hexdigest() != digest:
            raise ValueError("Node archive digest mismatch")
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode="r:xz") as bundle:
            entries = [item for item in bundle if item.name == f"{STEM}/bin/node"]
            if len(entries) != 1 or not entries[0].isfile() or not 0 < entries[0].size <= 200 * 1024 * 1024:
                raise ValueError("missing or ambiguous Node executable")
            content = bundle.extractfile(entries[0])
            if content is None:
                raise ValueError("Node executable unavailable")
            folder = Path(tempfile.mkdtemp(prefix="moteshift-node-", dir=parent))
            try:
                node = folder / "node"
                with content, node.open("xb") as output:
                    shutil.copyfileobj(content, output)
                if node.stat().st_size != entries[0].size:
                    raise ValueError("truncated Node executable")
                node.chmod(0o500)
                return folder
            except Exception:
                shutil.rmtree(folder)
                raise


def main() -> None:
    if (sys.platform != "linux" or platform.machine() != "x86_64"
            or os.environ.get("GITHUB_ACTIONS") != "true"):
        raise SystemExit("This helper is limited to the Linux x64 CI job")
    folder = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    if any(c in str(folder) for c in "\n\r"):
        raise SystemExit("invalid CI temporary directory")
    install = stage(folder / f"{STEM}.tar.xz", folder, DIGEST)
    with Path(os.environ["GITHUB_PATH"]).open("a", encoding="utf-8") as job_path:
        job_path.write(str(install) + "\n")
    print(f"Verified Node {VERSION}, isolated job-only executable")


if __name__ == "__main__":
    main()
