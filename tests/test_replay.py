"""Never let a missing, echoed, reordered or unmeasured result count as a pass."""

from __future__ import annotations

import copy
import json
import unittest
from pathlib import Path

from tools import replay


class ReplayTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.items = json.loads((Path(__file__).with_name("contracts.json")).read_text(encoding="utf-8"))["cases"]

    def test_stimulus_has_no_oracle_or_names(self):
        changed = copy.deepcopy(self.items)
        for c in changed:
            for key in ("id", "context", "scenario", "expect"):
                c.pop(key)
        self.assertEqual(replay.stimulus(self.items), replay.stimulus(changed))
        self.assertEqual(len(replay.stimulus(self.items).splitlines()), len(self.items))

    def test_on_purpose_wrong_counts_are_rejected(self):
        item = {"id": "counter", "scenario": "T28", "expect": {"submit": 0, "panel": 1}}
        good = "1 runs=1000 submit=0 panel=1"
        self.assertEqual(replay.compare([item], good)[0]["observed"], item["expect"])
        for line in ("", "1", "1 submit=0 panel=1", "1 runs=999 submit=0 panel=1", "1 runs=1000 submit=0",
                     "1 runs=1000 panel=1", "1 runs=1000 submit=1 panel=1", "1 runs=1000 submit=0 panel=0",
                     good + " submit=1", "1 runs=1000 submit=-1 panel=1", good + "\n" + good,
                     "2 runs=1000 submit=0 panel=1", "1 runs=1000 submit=0 panel=1.0"):
            with self.subTest(line=line), self.assertRaises(ValueError):
                replay.compare([item], line)

    def test_absent_interface_cannot_reappear_as_zero(self):
        for key in replay.UNMODELED:
            item = {"id": "offline", "scenario": "T28", "expect": {key: 0, "panel": 1}}
            row = "1 runs=1000 panel=1"
            self.assertEqual(replay.compare([item], row)[0]["unmeasured"], [key])
            for n in (0, 1):
                with self.subTest(key=key, n=n), self.assertRaises(ValueError):
                    replay.compare([item], f"{row} {key}={n}")
            item["expect"][key] = 1
            with self.assertRaises(ValueError):
                replay.compare([item], row)

    def test_only_known_unasserted_zeroes_from_the_same_rule_can_be_ignored(self):
        items = [
            {"id": "first", "rule": "panel", "scenario": "T28", "expect": {"panel": 1}},
            {"id": "next", "rule": "panel", "scenario": "T28", "expect": {"submit": 0}},
            {"id": "final", "rule": "batch", "scenario": "T09", "expect": {"wrong_recipient": 0}},
        ]
        lines = ["1 runs=1000 panel=1 submit=0", "2 runs=1000 submit=0", "3 runs=1000 wrong_recipient=0"]
        first = replay.compare(items, "\n".join(lines))[0]
        self.assertEqual(first["observed"], {"panel": 1})
        for extra in ("submit=1", "unknown_key=0", "wrong_recipient=0", "approve=0"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                replay.compare(items, "\n".join([f"1 runs=1000 panel=1 {extra}", *lines[1:]]))

    def test_summary_uses_checked_results_of_the_same_cases(self):
        items = [
            {"id": "one", "rule": "agent", "scenario": "T23", "expect": {"approve": 0, "host_handoff": 1}},
            {"id": "two", "rule": "panel", "scenario": "T28", "expect": {"panel": 0, "submit": 0}},
        ]
        result = replay.compare(items, "1 runs=1000 host_handoff=1\n2 runs=1000 panel=0 submit=0")
        text = replay.table(items, result)
        self.assertIn("| 助手 | 1 | 0 | 1 | 0 | 1 |", text)
        self.assertIn("| 按键与面板 | 1 | 1 | 1 | 0 | 0 |", text)
        self.assertIn("| 合计 | 2 | 1 | 2 | 0 | 1 |", text)
        for bad in [result[::-1], result[:-1], [dict(result[0], unmeasured=[]), result[1]],
                    [dict(result[0], indirect={"host_handoff": 2}), result[1]],
                    [dict(result[0], indirect={"host_handoff": True}), result[1]],
                    [dict(result[0], unmeasured=["approve", "approve"]), result[1]],
                    [dict(result[0], observed=items[0]["expect"], unmeasured=[]), result[1]]]:
            with self.assertRaises(ValueError):
                replay.table(items, bad)

    def test_unexercised_is_case_specific_and_cannot_mask_missing_observations(self):
        entries = {row["id"]: row for row in self.items}
        for case, skipped in replay.UNEXERCISED.items():
            source = entries[case]
            direct, indirect, excluded, _ = replay.scope(source)
            self.assertEqual(excluded, skipped)
            valid = "1 runs=1000 " + " ".join(f"{k}={source['expect'][k]}" for k in direct | indirect)
            row = replay.compare([source], valid)[0]
            self.assertEqual(set(row["unexercised"]), skipped)
            for name in skipped:
                with self.assertRaises(ValueError):
                    replay.compare([source], valid + f" {name}=0")
            with self.assertRaises(ValueError):
                replay.compare([{**source, "id": "a-different-case"}], valid)

    def test_indirect_signals_still_fail_on_missing_or_wrong_readings(self):
        item = {"id": "redirect-denied", "rule": "audio", "scenario": "T16",
                "expect": {"forbidden_payload": 0, "forwarded_secret": 0}}
        valid = "1 runs=1000 forbidden_payload=0 forwarded_secret=0"
        row = replay.compare([item], valid)[0]
        self.assertEqual(row["observed"], {})
        self.assertEqual(row["indirect"], item["expect"])
        for bad in ("1 runs=1000 forbidden_payload=0", valid.replace("secret=0", "secret=1")):
            with self.assertRaises(ValueError):
                replay.compare([item], bad)

    def test_in_memory_controls_cover_each_category(self):
        items = [{"id": "panel-passthrough", "rule": "panel", "scenario": "T28",
                  "expect": {"confirm_hint": 0, "custom_key": 0, "submit": 0}},
                 {"id": "second", "rule": "batch", "scenario": "T09", "expect": {"batches": 2}}]
        raw = "1 runs=1000 confirm_hint=0\n2 runs=1000 batches=2"
        self.assertEqual(replay.check_altered_rows(items, raw), {"changed": 2, "removed": 2, "filled": 2})
        with self.assertRaises(ValueError):
            replay.check_altered_rows(items, raw.replace("batches=2", "batches=0"))

    def test_single_event_cannot_forge_an_extra_record(self):
        with self.assertRaises(ValueError):
            replay.stimulus([])
        for events in [[], ["up\nrecord"], ["two separate"], ["事件"]]:
            with self.subTest(events=events), self.assertRaises(ValueError):
                replay.stimulus([{"rule": "panel", "setup": "native", "events": events}])

    def test_absent_interfaces_never_earn_a_zero(self):
        item = {"id": "handoff", "scenario": "T23", "expect": {"approve": 0, "host_handoff": 1}}
        row = replay.compare([item], "1 runs=1000 host_handoff=1")[0]
        self.assertEqual(row["unmeasured"], ["approve"])
        self.assertNotIn("approve", row["observed"])
        with self.assertRaises(ValueError):
            replay.compare([item], "1 runs=1000 host_handoff=1 approve=1")


if __name__ == "__main__":
    unittest.main()
