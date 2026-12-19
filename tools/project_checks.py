"""Offline structural checks for the public workspace. Never run a product scenario."""

from __future__ import annotations

import hashlib
import json
import posixpath
import re
import subprocess
from pathlib import Path, PurePosixPath
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
SCOPE_DIGEST = "ec8eb2df2b23735287b4452cda2c5c28a13adfef92bbdddde3e50bd5bd768b9f"
FEATURES = "docs/product/requirements.md"
SCENARIOS = "docs/verification/scenarios.md"
PROJECTS = "docs/research/projects.md"
CASES = "tests/contracts.json"
RISK_CASES = {
    "panel": {"panel-isolated", "panel-passthrough", "panel-context-change", "direct-only"},
    "audio": {"voice-finish", "voice-cancel", "voice-panic", "voice-revoke", "voice-private",
              "cancel-during-drain", "toggle-session", "redirect-denied"},
    "batch": {"batch-early", "batch-late", "batch-switch-machine", "batch-switch-window",
              "batch-switch-privacy", "batch-switch-conversation", "write-race"},
    "agent": {"prompt-queued-error", "prompt-lost-ack", "cancel-stale-turn",
              "cancel-session-only", "open-pending"},
}
DENIED_DIRS = {"local", "private", "outputs", "artifacts", ".env", "target", ".ssh",
               "node_modules", ".venv", "__pycache__", ".git", ".aws"}
DENIED_SUFFIXES = {
    ".key", ".pem", ".p12", ".pfx", ".cer", ".mobileprovision", ".sqlite", ".sqlite3",
    ".db", ".mp3", ".wav", ".pcm", ".m4a", ".flac", ".dmp", ".trace", ".har", ".pcap",
    ".log", ".pdf", ".zip", ".xlsx", ".dmg", ".msi", ".exe", ".pkg", ".msix",
}
SENSITIVE = re.compile(
    r"(?:[/]Users[/]|[/]home[/]|[A-Za-z]:[\\/]Users[\\/])[^/\s\\]+[/\\]"
    r"|-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----"
    r"|(?:gh[pousr]_|github_pat_|sk-(?:proj-)?)[A-Za-z0-9_-]{24,}"
    r"|https?://[^/\s@]+:[^/\s@]+@"
    r"|(?:^|\s)(?:[0-9a-f]{2}:){5}[0-9a-f]{2}(?=\s|$)",
    re.I | re.M,
)


def git(*args: str) -> bytes:
    return subprocess.check_output(["git", *args], cwd=ROOT)


def blocked_path(name: str) -> bool:
    path = PurePosixPath(name.lower())
    return bool(
        set(path.parts) & DENIED_DIRS
        or path.suffix in DENIED_SUFFIXES
        or (path.name.startswith(".env") and path.name != ".env.example")
        or path.name in {".netrc", ".npmrc", ".pypirc", "credentials", "id_rsa", "id_ed25519"}
    )


def load_files(staged: bool = False) -> tuple[dict[str, str], list[str]]:
    """Inspect exact index bytes at commit time. Ignore private, untracked work."""
    files: dict[str, str] = {}
    errors = []
    for record in git("ls-files", "-s", "-z").split(b"\0"):
        if not record:
            continue
        meta, raw_name = record.split(b"\t", 1)
        name = raw_name.decode("utf-8")
        mode, oid, stage = meta.decode().split()
        path = ROOT / name
        if blocked_path(name) or mode not in {"100644", "100755"} or stage != "0":
            errors.append(f"{name}: local/private, symlink, submodule or unmerged file")
            continue
        if not staged and (not path.is_file() or path.is_symlink()):
            errors.append(f"{name}: missing or unsafe working copy")
            continue
        data = git("cat-file", "blob", oid) if staged else path.read_bytes()
        if b"\0" in data or len(data) > 1024 * 1024:
            errors.append(f"{name}: binary or over 1 MiB, review packaging first")
            continue
        try:
            body = data.decode("utf-8")
        except UnicodeDecodeError:
            errors.append(f"{name}: expected UTF-8")
            continue
        if not body.endswith("\n") or b"\r" in data or "\ufffd" in body:
            errors.append(f"{name}: check UTF-8, LF and final newline")
        found = SENSITIVE.search(body)
        if found:
            line = body.count("\n", 0, found.start()) + 1
            errors.append(f"{name}:{line}: possible private data (value withheld)")
        files[name] = body
    return files, errors


def table(text: str, pattern: str, size: int) -> dict[str, list[str]]:
    result = {}
    for line in text.splitlines():
        if not line.startswith("| "):
            continue
        cells = [x.strip() for x in line.strip("|").split("|")]
        if not re.fullmatch(pattern, cells[0]):
            continue
        if cells[0] in result or len(cells) != size or not all(cells):
            raise ValueError(f"duplicate or malformed row {cells[0]}")
        result[cells[0]] = cells[1:]
    return result


def check_trace(files: dict[str, str]) -> list[str]:
    errors = []
    reqs = table(files[FEATURES], r"[A-I]\d\d", 7)
    tests = table(files[SCENARIOS], r"T\d\d", 5)
    digest = hashlib.sha256("".join(f"{i} {v[0]}\n" for i, v in reqs.items()).encode()).hexdigest()
    if len(reqs) != 72 or digest != SCOPE_DIGEST:
        errors.append("72 baseline IDs or original wording changed. Review scope explicitly.")
    if set(tests) != {f"T{i:02}" for i in range(1, 38)}:
        errors.append("scenario IDs must be T01..T37")
    linked = set()
    for test, row in tests.items():
        ids = row[1].split()
        if len(ids) != len(set(ids)) or not set(ids) <= set(reqs):
            errors.append(f"{test}: duplicate or unknown requirement")
        linked.update(ids)
    if set(reqs) - linked:
        errors.append("uncovered requirements: " + ", ".join(sorted(set(reqs) - linked)))
    sources = set(re.findall(r"^### (R\d\d)\b", files[PROJECTS], re.M))
    sources.update(re.findall(r"^\| (L\d\d) \|", files[FEATURES], re.M))
    for feature, row in reqs.items():
        refs = re.findall(r"\[([RL]\d\d)\]", row[4])
        if not refs or not set(refs) <= sources:
            errors.append(f"{feature}: unresolvable evidence IDs")
        if row[1] not in {"优先验证", "基础", "双机", "增强", "延后"}:
            errors.append(f"{feature}: missing planning group")
        for platform in row[2:4]:
            if not re.match(r"\*\*(原生|受限|外部|未知|暂缓)\*\*\s+\S", platform):
                errors.append(f"{feature}: platform status or condition missing")
    errors.extend(check_cases(json.loads(files[CASES]), set(tests)))
    return errors


def check_cases(data: dict, scenarios: set[str]) -> list[str]:
    if not isinstance(data, dict) or data.get("version") != 1 or not isinstance(data.get("cases"), list):
        return ["malformed case file"]
    errors = []
    seen = {k: set() for k in RISK_CASES}
    ids = set()
    for c in data["cases"]:
        if not isinstance(c, dict) or set(c) != {"id", "rule", "scenario", "context", "events", "expect"}:
            errors.append("missing or unexpected case fields")
            continue
        name, rule = c["id"], c["rule"]
        if not re.fullmatch(r"[a-z][a-z0-9-]+", name) or name in ids or rule not in seen:
            errors.append(f"{name}: duplicate or unknown case")
            continue
        ids.add(name)
        seen[rule].add(name)
        if c["scenario"] not in scenarios or not isinstance(c["context"], str) or not c["context"].strip():
            errors.append(f"{name}: scenario or context missing")
        if not c["events"] or not isinstance(c["events"], list) or not all(
            isinstance(x, str) and x.strip() for x in c["events"]
        ):
            errors.append(f"{name}: need ordered inputs")
        if not c["expect"] or not isinstance(c["expect"], dict) or not all(
            type(x) is int and x >= 0 for x in c["expect"].values()
        ):
            errors.append(f"{name}: expected non-negative observed counts")
    for rule, required in RISK_CASES.items():
        if required - seen[rule]:
            errors.append(f"{rule}: missing cases {sorted(required - seen[rule])}")
    return errors


def check_links(files: dict[str, str]) -> list[str]:
    errors = []
    for name, value in files.items():
        if not name.endswith(".md"):
            continue
        for dest in re.findall(r"\]\(([^)\s]+)\)", value):
            if dest.startswith(("https://", "#")):
                continue
            path = posixpath.normpath(posixpath.join(posixpath.dirname(name), unquote(dest.split("#")[0])))
            if path not in files:
                errors.append(f"{name}: missing or non-public target {path}")
    return errors


def check_workflows(files: dict[str, str]) -> list[str]:
    errors = []
    for name, text in files.items():
        if not name.startswith(".github/workflows/"):
            continue
        if re.search(r"pull_request_target|self-hosted|write-all|secrets\.|:\s*write\b", text):
            errors.append(f"{name}: privileged workflow not allowed during preparation")
        for ref in re.findall(r"^\s*(?:- )?uses:\s*(\S+)", text, re.M):
            if not re.fullmatch(r"actions/[a-z0-9-]+@[a-f0-9]{40}", ref):
                errors.append(f"{name}: action must use a pinned GitHub-owned commit")
    return errors


def check(staged: bool = False) -> list[str]:
    files, errors = load_files(staged)
    errors.extend(check_links(files))
    errors.extend(check_workflows(files))
    try:
        errors.extend(check_trace(files))
    except (KeyError, ValueError, TypeError) as exc:
        errors.append(f"invalid traceability data: {exc}")
    return errors
