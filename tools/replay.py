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


# Exact expectations retained for future probes. These particular
# sequences contain no attempt on the relevant route. An absent event in
# one case does not exempt the same field in any other case.
UNEXERCISED = {
    "panel-passthrough": {"submit"},
    "practice-cutoff": {"unconfirmed"},
    "cancel-during-drain": {"mixed_frame"},
    "external-unverified": {"new_upload"},
    "keep-unadopted": {"editor_writes"},
    "prompt-queued-error": {"retries"},
    "prompt-lost-ack": {"retries", "append"},
    "prompt-review-unknown": {"retries", "wake", "append"},
    "prompt-receive-crash": {"retries", "append"},
    "prompt-partial-proof": {"retries", "wake", "append"},
    "prompt-terminal": {"retries", "append"},
    "prompt-not-received": {"retries", "append"},
    "prompt-incomplete-page": {"retries", "wake", "append"},
    "cancel-session-only": {"cancel_b"},
    "cancel-admission-only": {"cancel_b"},
    "model-after-unknown": {"append"},
    "interrupt-lost": {"append"},
    "phrase-idle": {"wake"},
}

# External-sounding labels inferred from a decision, a simulated receipt,
# a marker or a change of synthetic version. Still checked, never counted
# as independent observations of the named external effects.
PROXIES = {
    "panel": {"background_enter", "target_enter", "remote_enter", "submit", "requested",
              "confirm_hint", "unconfirmed"},
    "audio": {"first_audio", "tail_words", "drafts", "hotkey_trigger", "host_handoff",
              "host_submit", "reported_sent", "premature_stop", "forbidden_payload", "forwarded_secret"},
    "batch": {"wrong_recipient", "new_transfer", "old_history", "writes", "sent"},
    "agent": {"append", "retries", "wake", "new_submit", "model_requests", "busy_model_requests",
              "host_receipts", "waking_query", "cancel_b", "session_cancel", "host_handoff",
              "interrupt_requests"},
}
PANEL_ENABLED = {"panel-context-change", "panel-loss-before", "panel-old-receiver"}


def scope(item: dict) -> tuple[set, set, set, set]:
    expected = item["expect"]
    missing = expected.keys() & UNMODELED
    skipped = UNEXERCISED.get(item["id"], set())
    if (not skipped <= expected.keys() or skipped & missing
            or any(type(v) is not int or v < 0 for v in expected.values())
            or any(expected[key] != 0 for key in missing | skipped)):
        raise ValueError("inconsistent limits on offline observations")
    present = expected.keys() - missing - skipped
    indirect = present & PROXIES.get(item.get("rule"), set())
    if item["id"] in PANEL_ENABLED:
        indirect |= present & {"panel"}
    return present - indirect, indirect, skipped, missing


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
    """Every declared observation must be present, including a measured zero."""
    lines = response.splitlines()
    if len(lines) != len(items):
        raise ValueError("missing or extra replay records")
    # A policy emits a common row across several scenarios. Unused,
    # known zeroes stay unscored. Never ignore a positive observation.
    known = {}
    for item in items:
        known.setdefault(item.get("rule"), set()).update(item["expect"])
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
        direct, indirect, skipped, missing = scope(item)
        for key, n in counts.items():
            if key in UNMODELED or key in skipped:
                raise ValueError(f'{item["id"]}: no offline observation for {key}')
            if key not in known[item.get("rule")] or (n and key not in item["expect"]):
                raise ValueError(f'{item["id"]}: unexpected measurement {key}')
        for key in direct | indirect:
            if counts.get(key) != item["expect"][key]:
                raise ValueError(f'{item["id"]}.{key}: expected {item["expect"][key]}, observed {counts.get(key)}')
        evidence.append({"case": item["id"], "scenario": item["scenario"],
                         "observed": {key: counts[key] for key in sorted(direct)},
                         "indirect": {key: counts[key] for key in sorted(indirect)},
                         "unexercised": sorted(skipped), "unmeasured": sorted(missing)})
    return evidence


def table(items: list[dict], results: list[dict]) -> str:
    """Summarize verified observations, never infer them from expected values."""
    labels = {"panel": "按键与面板", "audio": "音频", "batch": "草稿与目标", "agent": "助手"}
    kinds = ("observed", "indirect", "unexercised", "unmeasured")
    totals = {name: [0] * (1 + len(kinds)) for name in labels}
    if not items or len(items) != len(results):
        raise ValueError("missing replay evidence")
    for item, row in zip(items, results):
        if (row["case"] != item["id"] or item["rule"] not in labels
                or row["scenario"] != item["scenario"]):
            raise ValueError("inconsistent replay identity")
        group = totals[item["rule"]]
        group[0] += 1
        for i, (key, expected) in enumerate(zip(kinds, scope(item)), 1):
            data = row[key]
            if set(data) != expected or len(data) != len(expected):
                raise ValueError("inconsistent observation scope")
            if i <= 2 and (not isinstance(data, dict) or any(type(n) is not int for n in data.values())
                           or not data.items() <= item["expect"].items()):
                raise ValueError("unmatched observation")
            group[i] += len(data)
    lines = ["| 范围 | 合成案例 | 直接观察 | 间接指标 | 本案未触发 | 无对应接口 |", "|---|---:|---:|---:|---:|---:|"]
    for key, values in totals.items():
        lines.append("| " + labels[key] + " | " + " | ".join(map(str, values)) + " |")
    lines.append("| 合计 | " + " | ".join(str(sum(col)) for col in zip(*totals.values())) + " |")
    return "\n".join(lines)


def check_altered_rows(items: list[dict], response: str) -> dict[str, int]:
    """Independently change each assertion in memory. The real row must pass first."""
    results = compare(items, response)
    rows = response.splitlines()
    rejected = {"changed": 0, "removed": 0, "filled": 0}

    def reject(i, line, key, kind):
        original = rows[i]
        rows[i] = line
        try:
            compare(items, "\n".join(rows))
        except ValueError as error:
            if items[i]["id"] not in str(error) or key not in str(error):
                raise ValueError("wrong reason for rejection") from error
            rejected[kind] += 1
        else:
            raise ValueError(f'unchecked result: {items[i]["id"]}.{key}')
        finally:
            rows[i] = original

    for i, result in enumerate(results):
        tokens = rows[i].split()
        for name in ("observed", "indirect"):
            for key, value in result[name].items():
                j = next(j for j, token in enumerate(tokens) if token.startswith(key + "="))
                reject(i, " ".join(tokens[:j] + [f"{key}={value + 1}"] + tokens[j + 1:]), key, "changed")
                reject(i, " ".join(tokens[:j] + tokens[j + 1:]), key, "removed")
        for key in result["unexercised"] + result["unmeasured"]:
            reject(i, f"{rows[i]} {key}=0", key, "filled")
    return rejected


def run(env: dict[str, str], verbose: bool = False) -> None:
    items = json.loads((ROOT / "tests/contracts.json").read_text(encoding="utf-8"))["cases"]
    outcome = subprocess.run(
        ["cargo", "run", "--quiet", "--offline", "--locked", "--example", "m0-replay"],
        input=stimulus(items), text=True, encoding="utf-8", stdout=subprocess.PIPE,
        check=True, env=env, cwd=ROOT, timeout=120,
    )
    measured = compare(items, outcome.stdout)
    summary = table(items, measured)
    rejected = check_altered_rows(items, outcome.stdout)
    if verbose:
        for row in measured:
            print(json.dumps(row, sort_keys=True))
        print(summary)
    print(f"Replay rejected {rejected['changed']} changed, {rejected['removed']} removed and "
          f"{rejected['filled']} fabricated zeroes in memory.")
    print(f"M0: {len(measured)} synthetic cases x 1000, {sum(len(r['observed']) for r in measured)} "
          f"direct checks, {sum(len(r['indirect']) for r in measured)} indirect checks, "
          f"{sum(len(r['unexercised']) for r in measured)} not exercised, "
          f"{sum(len(r['unmeasured']) for r in measured)} interfaces unavailable. "
          "No hardware or host access.")
