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
