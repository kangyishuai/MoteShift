"""The specification is not a product test. Assert the checks reject known mistakes."""

from __future__ import annotations

import copy
import json
import unittest
from pathlib import Path

from tools import project_checks as checks

ROOT = Path(__file__).resolve().parents[1]


class ScopeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = {
            name: (ROOT / name).read_text(encoding="utf-8")
            for name in (checks.FEATURES, checks.SCENARIOS, checks.PROJECTS, checks.CASES, checks.COVERAGE)
        }

    def test_current_scope_is_consistent(self):
        self.assertEqual(checks.check_trace(self.files), [])

    def test_map_is_complete_and_each_scenario_matches_in_both_directions(self):
        self.assertEqual(checks.check_coverage(self.files), [])
        report = self.files[checks.COVERAGE]
        row = next(line for line in report.splitlines() if line.startswith("| A01 |"))
        cells = row.split("|")
        for column, replacement in [
            (1, " A99 "), (2, " 已通过 "), (2, " 延后 "), (3, " [public](https://example.org) "),
            (4, " — "), (5, " T01 T01 "), (5, " T02 ")
        ]:
            changed = cells.copy()
            changed[column] = replacement
            files = self.files.copy()
            files[checks.COVERAGE] = report.replace(row, "|".join(changed))
            with self.subTest(replacement=replacement):
                self.assertTrue(checks.check_coverage(files))
        absent = self.files.copy()
        absent[checks.COVERAGE] = report.replace(row, "")
        self.assertTrue(checks.check_coverage(absent))
        duplicate = self.files.copy()
        for variant in [row, row.replace("| A01 ", "|A01"), row.strip("|"), "  " + row]:
            duplicate[checks.COVERAGE] = report + variant
            with self.subTest(variant=variant), self.assertRaisesRegex(ValueError, "duplicate"):
                checks.check_coverage(duplicate)
        duplicate[checks.COVERAGE] = report + row.replace("| A01 ", "|Z99")
        self.assertTrue(checks.check_coverage(duplicate))

    def test_scope_wording_is_reviewed(self):
        files = self.files.copy()
        files[checks.FEATURES] = files[checks.FEATURES].replace("两种平台", "部分平台", 1)
        self.assertIn("original wording", " ".join(checks.check_trace(files)))

    def test_duplicate_scenario(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            checks.table("| T01 | a |\n| T01 | b |", r"T\d\d", 2)

    def test_unknown_feature(self):
        files = self.files.copy()
        files[checks.SCENARIOS] = files[checks.SCENARIOS].replace("A01 A03", "A01 A99 A03", 1)
        self.assertIn("unknown requirement", " ".join(checks.check_trace(files)))

    def test_broken_reference(self):
        files = self.files.copy()
        files[checks.FEATURES] = files[checks.FEATURES].replace("[R01]", "[R99]", 1)
        self.assertIn("unresolvable evidence", " ".join(checks.check_trace(files)))

    def test_every_risk_has_inputs_and_an_oracle(self):
        data = json.loads(self.files[checks.CASES])
        items = {case["id"]: case for case in data["cases"]}
        self.assertEqual(items["panel-isolated"]["expect"]["background_enter"], 0)
        self.assertEqual(items["direct-only"]["expect"]["target_enter"], 1)
        self.assertEqual(items["observe-next"]["expect"], items["observe-reversed"]["expect"])
        self.assertEqual(items["observe-cancel"]["expect"]["published"], 0)
        self.assertEqual(items["observe-busy"]["expect"]["admissions"], 1)
        self.assertEqual(items["observe-reused"]["expect"]["pending_run"], 2)
        practice = {name: r["expect"] for name, r in items.items() if r["setup"] == "practice"}
        self.assertEqual(len(practice), 7)
        self.assertEqual({name for name, row in practice.items() if row["reviews"]},
                         {"practice-confirmed", "practice-orphan"})
        self.assertEqual({name for name, row in practice.items() if row["unconfirmed"]},
                         {"practice-release-lost"})
        self.assertEqual(practice["practice-replaced"]["missing_up"], 1)
        self.assertEqual(practice["practice-confirmed"]["repeats"], 1)
        for suffix, picked, requested in [("once", 1, 1), ("changed", 1, 0), ("unknown", 0, 0)]:
            row = items["local-window-" + suffix]["expect"]
            self.assertEqual((row["selected"], row["wrong_window"], row["requested"]), (picked, 0, requested))
        self.assertEqual(items["panel-isolated"]["expect"]["confirm_hint"], 1)
        for name in ("external-draft-cancel", "external-direct-cancel"):
            self.assertEqual(items[name]["expect"]["hotkey_trigger"], 1)
        for name in ("model-after-unknown", "prompt-queued-error", "prompt-lost-ack",
                     "prompt-review-unknown", "prompt-receive-crash", "prompt-incomplete-page"):
            self.assertEqual(items[name]["expect"]["host_receipts"], 1)
        for name in ("editor-stale", "editor-version", "editor-unknown", "editor-once", "write-race"):
            self.assertEqual(items[name]["expect"]["old_draft"], 1)
        self.assertEqual(items["voice-finish"]["expect"]["tail_words"], 1)
        for suffix, expected in [
            ("cancel-early", (0, 0, 0)), ("cancel-active", (1, 0, 1)), ("current-only", (1, 1, 0)),
            ("lost", (1, 0, 1)), ("last-second", (0, 0, 0)),
        ]:
            row = items["launch-" + suffix]["expect"]
            self.assertEqual((row["bound"], row["handed_over"], row["stopped"]), expected)
            self.assertEqual(row["wrong_attempt"], 0)
        for when, accepted in (("before", 0), ("after", 1)):
            self.assertEqual(items[f"remote-change-{when}-seal"]["expect"],
                             {"accepted": accepted, "refused": 2 - accepted})
        for name, accepted in [("tap-before-sample", 0), ("tap-finish-cut", 0), ("tap-finish-tail", 1)]:
            self.assertEqual(items[name]["expect"]["accepted"], accepted)
        for name in ("stream-early", "stream-cancel", "stream-partial", "stream-complete"):
            self.assertEqual(items[name]["expect"]["offers"], int(name == "stream-complete"))
        for reason in ("cancel", "panic", "private", "revoke"):
            result = items["voice-" + reason]["expect"]
            self.assertEqual((result["new_upload"], result["late_delivery"]), (0, 0))
        self.assertEqual(items["batch-early"]["expect"], items["batch-late"]["expect"])
        self.assertEqual(items["batch-early"]["expect"]["shared_batches"], 1)
        self.assertEqual(items["batch-early"]["expect"]["old_draft"], 1)
        self.assertEqual(items["batch-revoke"]["expect"]["batches"], 1)
        for scope in ("machine", "window", "conversation", "privacy"):
            row = items["batch-switch-" + scope]["expect"]
            self.assertEqual((row["shared_batches"], row["batches"], row["old_draft"]), (0, 2, 1))
        for case in ("prompt-queued-error", "prompt-lost-ack"):
            result = items[case]["expect"]
            self.assertEqual((result["retries"], result["wake"], result["append"]), (0, 0, 0))
        for name, expected in [("model-lost", 1), ("model-lost-busy", 1), ("model-after-unknown", 0)]:
            result = items[name]["expect"]
            self.assertEqual((result["model_requests"], result["new_submit"], result["blocked_sessions"]),
                             (expected, 0, 1))
        self.assertEqual(items["cancel-admission-only"]["expect"]["host_handoff"], 1)
        self.assertEqual(items["interrupt-lost"]["expect"]["interrupt_requests"], 1)
        self.assertEqual(items["no-interrupt-during-hold"]["expect"]["interrupt_requests"], 0)
        self.assertEqual(items["cancel-stale-turn"]["expect"]["cancel_b"], 0)
        for label, expected in [
            ("view-without-mark", (0, 0, 0, 0)), ("view-choose-once", (0, 1, 1, 0)),
            ("view-after-stop", (0, 0, 0, 0)), ("view-lost-receipt", (1, 0, 0, 1)),
        ]:
            result = items[label]["expect"]
            self.assertEqual(tuple(result[k] for k in ("first_marks", "second_marks", "receipts", "unconfirmed")), expected)
        self.assertEqual(items["open-pending"]["expect"]["correct_target"], 1)
        for key, n in (("task-window-selected", 1), ("task-window-dropped", 0)):
            self.assertEqual(items[key]["expect"], {"selected": 1, "wrong_window": 0, "requested": n})

    def test_reject_missing_duplicate_or_invalid_counter(self):
        cases = json.loads(self.files[checks.CASES])
        known = set(checks.table(self.files[checks.SCENARIOS], r"T\d\d", 5))
        for key in ("missing", "duplicate", "counter"):
            bad = copy.deepcopy(cases)
            if key == "missing":
                bad["cases"] = bad["cases"][1:]
            elif key == "duplicate":
                bad["cases"].append(bad["cases"][0])
            else:
                bad["cases"][0]["expect"]["submit"] = -1
            self.assertTrue(checks.check_cases(bad, known), key)

    def test_reject_changed_safety_expectations(self):
        cases = json.loads(self.files[checks.CASES])
        known = set(checks.table(self.files[checks.SCENARIOS], r"T\d\d", 5))
        for case in cases["cases"]:
            for key, value in list(case["expect"].items()):
                with self.subTest(case=case["id"], key=key):
                    case["expect"][key] = 1 - value
                    self.assertTrue(checks.check_cases(cases, known))
                    case["expect"][key] = value

    def test_reject_reordered_events_and_wrong_scenarios(self):
        cases = json.loads(self.files[checks.CASES])
        known = set(checks.table(self.files[checks.SCENARIOS], r"T\d\d", 5))
        items = {case["id"]: case for case in cases["cases"]}
        for name, key, changed in (
            ("meter-single", "events", items["meter-silent"]["events"]),
            ("meter-withdrawn", "scenario", "T07"),
            ("meter-cutoff", "setup", "buffered"),
            ("meter-no-release", "events", ["physical_press", "end_meter"]),
            ("batch-late", "events", items["batch-early"]["events"]),
            ("prompt-queued-error", "scenario", "T01"),
            ("phrase-lost", "setup", "idle"),
            ("phrase-idle", "events", ["submit_a"]),
            ("model-lost", "events", ["change_model", "change_model"]),
            ("model-lost-busy", "setup", "idle"),
            ("model-after-unknown", "scenario", "T19"),
            ("external-direct-cancel", "setup", "external_draft"),
            ("editor-version", "events", ["precheck", "commit_editor"]),
            ("editor-unknown", "setup", "paste"),
            ("remove-adopted", "events", ["precheck", "forget_result"]),
            ("keep-unadopted", "setup", "continuous"),
            ("remove-unknown", "scenario", "T10"),
            ("clear-lost", "expect", {"writes": 2, "found": 2, "missed": 1}),
            ("clear-earlier-version", "events", ["clear_without_reply", "read_clear"]),
            ("clear-followed-by-input", "scenario", "T18"),
            ("clear-cancelled", "setup", "continuous"),
            ("draft-undo-lost", "setup", "editor"),
            ("draft-old-window", "events", ["refused_merge", "repeat_merge"]),
            ("draft-optimistic", "expect", {"writes": 1, "found": 1, "missed": 0}),
            ("outbox-unknown", "scenario", "T09"),
            ("outbox-cancelled", "events", ["show", "confirm", "ack"]),
            ("outbox-rechecked", "setup", "continuous"),
            ("outbox-refused", "expect", {"sent": 2, "settled": 1, "unknown": 0}),
            ("parcel-adopt-lost", "setup", "continuous"),
            ("parcel-new-edit", "events", ["receive_without_reply", "read_receive"]),
            ("parcel-refused", "scenario", "T09"),
            ("draft-merge-lost", "events", ["merge_without_reply", "read_merge"]),
            ("draft-merge-old", "scenario", "T10"),
            ("draft-merge-scope", "setup", "continuous"),
            ("draft-merge-refused", "expect", {"writes": 1, "found": 1, "missed": 0}),
            ("shortcut-unknown", "setup", "source"),
            ("shortcut-private", "events", ["down_a", "up_b"]),
            ("panel-isolated", "setup", "native"),
            ("panel-isolated", "events", ["release", "physical_ok", "open_panel"]),
            ("cancel-during-drain", "events", ["cancel", "release", "late_final"]),
            ("tap-before-sample", "events", ["begin", "first_frame", "finish", "payload"]),
            ("tap-finish-cut", "scenario", "T08"),
            ("tap-finish-tail", "setup", "toggle"),
            ("stream-cancel", "events", items["stream-complete"]["events"]),
            ("stream-early", "scenario", "T34"),
            ("stream-partial", "setup", "buffered"),
            ("stream-complete", "events", ["frame", "partial", "ack"]),
            ("cancel-stale-turn", "events", ["stop_a_requested", "stop_a_arrives"]),
            ("interrupt-lost", "setup", "shared_session"),
            ("cancel-admission-only", "setup", "turn_checked"),
            ("direct-only", "expect", {"target_enter": True, "custom_key": 0, "panel": 0}),
        ):
            with self.subTest(case=name):
                old = items[name][key]
                items[name][key] = changed
                self.assertTrue(checks.check_cases(cases, known))
                items[name][key] = old


class RepositoryTests(unittest.TestCase):
    def test_private_data(self):
        examples = [
            "/" + "Users" + "/sample/test",
            "/" + "home" + "/sample/project",
            "C:" + "\\Users" + "\\demo\\file",
            "ghp" + "_" + "x" * 36,
            "https://" + "user" + ":" + "pass" + "@example.invalid",
            ":".join(["01"] * 6),
        ]
        for value in examples:
            self.assertIsNotNone(checks.SENSITIVE.search(value))
        self.assertIsNone(checks.SENSITIVE.search("https://example.invalid/docs"))

    def test_private_paths(self):
        for name in ("local/log.md", "outputs/data.tsv", "x/.env.dev", "secret.P12", "mic.wav", "dumps/db.sqlite", "editor.VSIX"):
            self.assertTrue(checks.blocked_path(name), name)
        self.assertFalse(checks.blocked_path("docs/research/projects.md"))

    def test_markdown_links_must_resolve_in_tree(self):
        ok = {"docs/a.md": "[b](../b.md)", "b.md": "# b"}
        self.assertEqual(checks.check_links(ok), [])
        self.assertTrue(checks.check_links({"docs/a.md": ok["docs/a.md"]}))

    def test_untrusted_workflow(self):
        for snippet in ("uses: actions/checkout@main", "on: pull_request_target", "contents: write"):
            self.assertTrue(checks.check_workflows({".github/workflows/demo.yml": snippet}))


if __name__ == "__main__":
    unittest.main()
