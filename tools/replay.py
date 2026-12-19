"""Run offline M0 behavior and verify measured counts in a separate process."""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOKEN = re.compile("[a-z][a-z0-9_]*")
# These assertions concern interfaces absent from the offline harness. Keep
# them in the specification without turning their absence into zero evidence.
UNMODELED = {"local_enter", "custom_key", "auto_send", "claimed_recall",
             "kill_process", "reply", "approve", "interrupt"}


def stimulus(items: list[dict]) -> str:
    """The Rust process never sees names, scenario IDs, text or expected results."""
    lines = []
    for item in items:
        tokens = [item["rule"], item["setup"], *item["events"]]
        if not item["events"] or not all(isinstance(t, str) and TOKEN.fullmatch(t) for t in tokens):
            raise ValueError("invalid event token")
        lines.append(" ".join(tokens))
    if not lines:
        raise ValueError("no scenarios")
    return "\n".join(lines) + "\n"


def compare(items: list[dict], response: str) -> list[dict]:
    """A missing counter or record is a failure, even if its expected value is zero."""
    lines = response.splitlines()
    if len(lines) != len(items):
        raise ValueError("missing or extra replay records")
    evidence = []
    for index, (item, line) in enumerate(zip(items, lines), start=1):
        fields = line.split()
        if not fields or fields[0] != str(index):
            raise ValueError(f"record {index}: invalid sequence")
        counts = {}
        for token in fields[1:]:
            name, _, raw = token.partition("=")
            if not TOKEN.fullmatch(name) or not re.fullmatch("[0-9]+", raw) or name in counts:
                raise ValueError(f"record {index}: malformed or duplicate measurement")
            counts[name] = int(raw)
        if counts.pop("runs", None) != 1000:
            raise ValueError(f"record {index}: incomplete repetitions")
        missing = []
        for key, value in item["expect"].items():
            if key in UNMODELED and key not in counts and value == 0:
                missing.append(key)
                continue
            if counts.get(key) != value:
                raise ValueError(f'{item["id"]}.{key}: expected {value}, observed {counts.get(key)}')
        evidence.append({"case": item["id"], "scenario": item["scenario"],
                         "observed": {key: counts[key] for key in item["expect"] if key in counts},
                         "unmeasured": missing})
    return evidence


def run(env: dict[str, str], verbose: bool = False) -> None:
    items = json.loads((ROOT / "tests/contracts.json").read_text(encoding="utf-8"))["cases"]
    outcome = subprocess.run(
        ["cargo", "run", "--quiet", "--offline", "--locked", "--example", "m0-replay"],
        input=stimulus(items), text=True, encoding="utf-8", stdout=subprocess.PIPE,
        check=True, env=env, cwd=ROOT, timeout=120,
    )
    measured = compare(items, outcome.stdout)
    if verbose:
        for row in measured:
            print(json.dumps(row, sort_keys=True))
    print(f"M0: {len(measured)} synthetic cases x 1000, {sum(len(r['observed']) for r in measured)} "
          f"measurements matched; {sum(len(r['unmeasured']) for r in measured)} unmeasured. "
          "No hardware or host access.")
