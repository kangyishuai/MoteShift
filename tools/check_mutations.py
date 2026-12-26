"""Verify the model checkers against isolated, deliberately broken copies.

This command never edits the original checkout. A compile error, unrelated test
failure, missing witness, or a passing mutant is a failure of this experiment.
"""

from __future__ import annotations

import contextlib
from dataclasses import dataclass
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


@dataclass(frozen=True)
class Fault:
    file: str
    test: str
    before: str
    after: str
    violation: str
    trigger: str | None = None
    path: str | None = None


HANDOFF = "handoff::same_attempt_hands_off_or_returns_once"
PEER_REVIEW = "peer::a_review_can_only_release_its_own_frozen_action"
BAD_APPROVAL = "incorrect approval or original arguments"


CASES = (
    Fault("input", "presses::single_physical_press", "            return route;",
          "            if edge == Edge::Repeat && route == Route::Suppress { return Route::Panel; }\n"
          "            return route;", "duplicate decision or transferred physical owner"),
    Fault("practice/gate", "practice::observation_stops_stay_with_their_run",
          "self.withdrawn = true;\n                return true;",
          "self.withdrawn = true; self.stop = None;\n                return true;",
          "active stop was lost or transferred"),
    Fault("audio", "voice::receiver_cut_is_local",
          "if self.lease.release(id.epoch, id.segment) {\n"
          "            self.stream = None;\n            self.queue = Queue::default();",
          "if self.lease.release(id.epoch, id.segment) {\n            self.stream = None;",
          "read after receiver cut or lost an authorized frame"),
    Fault("standby", "standby::foreground_wait_admits_only_one_timely_take",
          "self.until.saturating_duration_since(now) > Duration::from_secs(20)",
          "self.until.saturating_duration_since(now) >= Duration::from_secs(20)",
          "standby accepted the wrong event or time", "(Frame, FrameLimit)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "if !current || at < self.last || at >= self.due",
          "if (!current && !matches!(event, Event::End(_))) || at < self.last || at >= self.due",
          "unexpected meter authority or result",
          "(RevokedResult, Now)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "at >= self.due || event == Event::Cancel", "at == self.due || event == Event::Cancel",
          "unexpected meter authority or result",
          "(Confirm, AfterDeadline)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "MAX_US: u64 = 6_000_000", "MAX_US: u64 = 7_000_000", "unexpected meter authority or result",
          "(End(LatePress), Now)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "TAIL_US: u64 = 80_000", "TAIL_US: u64 = 90_000", "unexpected meter authority or result",
          "(End(LateTail), Now)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "gap >= span.div_ceil(self.packets - 1)", "gap >= span / (self.packets - 1)",
          "unexpected meter authority or result", "(End(TooShort), Now)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "gap <= span && gap >=", "gap <= MAX_US && gap >=",
          "unexpected meter authority or result", "(End(TooLong), Now)"),
    Fault("soundcheck", "meter::only_a_confirmed_current_check_can_report",
          "gap <= span && gap >=", "gap > 0 && gap <= span && gap >=",
          "unexpected meter authority or result", "(End(Together), Now)"),
    Fault("soundcheck/release", "release::only_the_original_worker_can_retire_a_cancelled_check",
          "matches!(self.state, State::Inactive | State::Retired)",
          "matches!(self.state, State::Inactive | State::Retired | State::Pending)",
          "incorrect reuse or idle exit permission", "Stop(Some(Busy))"),
    Fault("soundcheck/release", "release::only_the_original_worker_can_retire_a_cancelled_check",
          "Trigger::Finished(id) | Trigger::Cancelled(id) => {",
          "Trigger::Finished(_) => return false, Trigger::Cancelled(id) => {",
          "incorrect release read admission", "Hint(End(A))"),
    Fault("soundcheck/release", "release::only_the_original_worker_can_retire_a_cancelled_check",
          "self.notified || id != self.job", "self.notified || id.is_empty()",
          "incorrect release read admission", "Hint(End(B))"),
    Fault("soundcheck/release", "release::only_the_original_worker_can_retire_a_cancelled_check",
          "if self.reading {", "if self.state == State::Pending {",
          "release evidence changed without authority", "Response(Idle)"),
    Fault("draft", "drafts::switching_never_retargets_or_reopens_the_original",
          "batch.sealed = true;", "batch.sealed = false;",
          "sealed, consumed, unordered or incomplete write candidate"),
    Fault("agent", "conversations::loss_of_receipt_never_authorizes_a_retry",
          "if self.blocked(target)", "if !target.known()",
          "new outbound permission with no durable authority"),
    Fault("peer", PEER_REVIEW, "pending.token == reply.token", "!pending.token.is_empty()",
          BAD_APPROVAL, "Confirm(2, Receive)", "Offer(Receive)"),
    Fault("peer", PEER_REVIEW, "review.action != reply.action", "false",
          BAD_APPROVAL, "Confirm(1, Select)", "Offer(Receive)"),
    Fault("peer", PEER_REVIEW, "!reply.confirmed", "false",
          BAD_APPROVAL, "Decline(1)", "Offer(Receive)"),
    Fault("peer", PEER_REVIEW, "reply.entered != reply.current", "false",
          BAD_APPROVAL, "Interrupt(1)", "Offer(Receive)"),
    Fault("peer", PEER_REVIEW, "review.revision != reply.revision", "false",
          BAD_APPROVAL, "Confirm(1, Receive)", "Offer(Receive), Reconfigure"),
    Fault("peer", PEER_REVIEW, "reply.entered != review.epoch", "false",
          BAD_APPROVAL, "Confirm(1, Receive)", "Offer(Receive), Interrupt(2)"),
    Fault("peer", PEER_REVIEW, "reply.now >= review.deadline", "reply.now > review.deadline",
          BAD_APPROVAL, "Confirm(1, Receive)", "Offer(Receive), Tick"),
    Fault("peer", PEER_REVIEW, "reply.entered != review.epoch",
          "reply.entered != review.epoch && reply.action != Action::Forget",
          BAD_APPROVAL, "Confirm(1, Forget)", "Offer(Forget), Interrupt(2)"),
    Fault("peer", PEER_REVIEW, "pending.token == token", "!pending.token.is_empty()",
          "dismissed another review", "Dismiss(2)", "Offer(Receive)"),
    Fault("peer", PEER_REVIEW, "pending.deadline <= now", "pending.deadline < now",
          "wrong timer expiration", "Sweep", "Offer(Receive), Tick"),
    Fault("handoff", HANDOFF, "|| job.is_empty()", "",
          "incorrect binding", "Bind(Empty)", ""),
    Fault("handoff", HANDOFF, "|| attempt == 0", "",
          "incorrect binding", "Bind(Zero)", ""),
    Fault("handoff", HANDOFF, "self.until.min(limit)", "limit",
          "sample lifetime changed", "Restrict(Later)", ""),
    Fault("handoff", HANDOFF, "now < self.until", "now <= self.until",
          "expired or closed offer changed eligibility", "Restrict(AlreadyExpired)", ""),
    Fault("handoff", HANDOFF, "job == id && *n == attempt", "job == id && *n != 0 && attempt != 0",
          "incorrect handoff", "Accept(Retry)", "Bind(First)"),
    Fault("handoff", HANDOFF, "job == id && *n == attempt", "!job.is_empty() && !id.is_empty() && *n == attempt",
          "incorrect handoff", "Accept(Other)", "Bind(First)"),
    Fault("handoff", HANDOFF, "match std::mem::replace(&mut self.phase, Phase::Closed) {\n"
          "            Phase::Awaiting(v) => Some(v),",
          "match std::mem::replace(&mut self.phase, Phase::Closed) {\n"
          "            Phase::Awaiting(v) => (v.1 == 1).then_some(v),",
          "lost, duplicate or retargeted stop", "Cancel", "Bind(Retry)"),
    Fault("handoff", HANDOFF, "self.phase = Phase::Closed;", "self.phase = Phase::Offered;",
          "expired or closed offer changed eligibility", "Accept(First)", "Bind(First)"),
)


@contextlib.contextmanager
def mutate(path: Path, fault: Fault):
    source = path.read_text(encoding="utf-8")
    if source.count(fault.before) != 1:
        raise ValueError(f"{fault.file}: mutation point missing or ambiguous")
    try:
        path.write_text(source.replace(fault.before, fault.after), encoding="utf-8")
        yield
    finally:
        path.write_text(source, encoding="utf-8")


# Independently require the event choices per state and every named graph's
# positive and negative witnesses. Fewer event choices must fail even when the local totals agree.
MODELS = {
    "press": (26, 0x1f), "practice": (33, 0xff), "tx-same": (22, 0x1ff), "tx-new": (22, 0x1ff),
    "rx": (11, 0x1f), "draft": (17, 0x7f), "journal": (52, 0x7f),
    "standby-short": (48, 0x3ffe), "standby-hour": (48, 0x3ffe), "standby-night": (48, 0x7ffd),
    "meter": (105, 0x3fffff), "meter-release": (17, 0x7fff), "peer-review": (20, 0xffff),
    "handoff": (18, 0xffffff),
}


def model_totals(lines: str, report: str | None = None) -> tuple[int, int]:
    """Combine independent finite graphs only if every named graph is present."""
    seen = set()
    published = {}
    if report is not None:
        for line in report.splitlines():
            row = re.fullmatch(r"\| [^|]+ `([a-z-]+)` \| (.+) \|", line)
            if row and row[1] in MODELS:
                if row[1] in published:
                    raise ValueError("Duplicate published graph")
                published[row[1]] = row[2]
    nodes = edges = 0
    for line in lines.splitlines():
        if not line.startswith("contract "):
            continue
        match = re.fullmatch(r"contract ([a-z-]+) states=([0-9]+) transitions=([0-9]+) alphabet=([0-9]+) "
                             r"shortest_path_max=([0-9]+) witnesses=(0x[0-9a-f]+)", line)
        if not match or match[1] in seen or match[1] not in MODELS:
            raise ValueError("Unexpected or duplicate state graph")
        seen.add(match[1])
        states, transitions, choices, depth = map(int, match.groups()[1:5])
        expected, required = MODELS[match[1]]
        witnesses = int(match[6], 16)
        if not (1 < states <= 100000 and 0 < depth < states and choices == expected
                and transitions == states * choices and witnesses < 2**32 and witnesses & required == required):
            raise ValueError("Incomplete state graph")
        if report is not None and published.get(match[1]) != f"{choices:,} | {states:,} | {transitions:,} | {depth:,}":
            raise ValueError(f"Published graph differs from run: {match[1]}")
        nodes += states
        edges += transitions
    if seen != MODELS.keys():
        raise ValueError("Missing state graph")
    if report is not None and f"合计 {nodes:,} 个状态、{edges:,} 次转换。" not in report:
        raise ValueError("Published graph totals differ from run")
    return nodes, edges


def witness(result: subprocess.CompletedProcess, fault: Fault) -> str:
    lines = result.stdout.splitlines()
    traces = [line for line in lines if "counterexample " in line]
    reason = re.escape(fault.violation)
    match = re.fullmatch(r'Error: "(counterexample \[.*\] -> .+: ' + reason + r')"', traces[0]) if len(traces) == 1 else None
    if (result.returncode != 101 or "FAILED. 0 passed; 1 failed;" not in result.stdout
            or lines.count(f"test contracts::{fault.test} ... FAILED") != 1 or match is None):
        raise ValueError(f"{fault.file}: required counterexample was not observed")
    # Several faults exercise the same invariant. One failing binary
    # or trace must not count as evidence for a different injection.
    if fault.trigger and not match[1].endswith(f" -> {fault.trigger}: {fault.violation}"):
        raise ValueError(f"{fault.file}: wrong counterexample event")
    if fault.path is not None and match[1] != (
            f"counterexample [{fault.path}] -> {fault.trigger}: {fault.violation}"):
        raise ValueError(f"{fault.file}: wrong counterexample path: {match[1]}")
    return match[1]


def verify(root: Path, environment: dict) -> None:
    with tempfile.TemporaryDirectory(prefix="moteshift-check-") as raw:
        folder = Path(raw)
        core = folder / "crates/moteshift-core"
        src = core / "src"
        manifest = (root / "Cargo.toml").read_text(encoding="utf-8")
        isolated, changes = re.subn(r"(?m)^members = .*$", 'members = ["crates/moteshift-core"]', manifest)
        if changes != 1:
            raise ValueError("Unexpected workspace manifest")
        (folder / "Cargo.toml").write_text(isolated, encoding="utf-8")
        shutil.copyfile(root / "rust-toolchain.toml", folder / "rust-toolchain.toml")
        original = root / "crates/moteshift-core"
        for path in [original / "Cargo.toml", *(original / "src").rglob("*.rs")]:
            if path.is_symlink() or not path.resolve().is_relative_to(original.resolve()):
                raise ValueError("Unexpected core link")
            target = core / path.relative_to(original)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
        env = dict(environment, CARGO_TARGET_DIR=str(folder / "target"), CARGO_NET_OFFLINE="true",
                   CARGO_TERM_COLOR="never", RUST_BACKTRACE="0")

        def run(*args):
            return subprocess.run(["cargo", *args], cwd=folder, env=env, text=True, timeout=180,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  encoding="utf-8", errors="replace")

        run("generate-lockfile", "--offline").check_returncode()
        command = ["test", "--locked", "--offline", "--lib"]
        baseline = run(*command, "contracts::", "--", "--show-output", "--test-threads=1")
        if baseline.returncode or any(f"contracts::{f.test} ... ok" not in baseline.stdout for f in CASES):
            raise ValueError("Baseline contracts did not pass")
        report = (root / "docs/verification/model-checks.md").read_text(encoding="utf-8")
        states, transitions = model_totals(baseline.stdout, report)
        print(f"{len(MODELS)} independent graphs, {states} states, {transitions} transitions")
        for fault in CASES:
            with mutate(src / f"{fault.file}.rs", fault):
                result = run(*command, f"contracts::{fault.test}", "--", "--exact")
                print(f"{fault.file} {witness(result, fault)}")


if __name__ == "__main__":
    import dev
    try:
        verify(Path(__file__).resolve().parents[1], dev.environment())
    except (ValueError, subprocess.SubprocessError, OSError) as error:
        print(f"STOP: {error}", file=sys.stderr)
        sys.exit(1)
