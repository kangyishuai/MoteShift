"""Reconstruct time from anonymous counters. A long run never proves an input."""
from pathlib import Path
import copy
import json
import unittest

from tools import tray_day as day


class DayTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.path = Path(__file__).resolve().parents[1] / "docs/verification/tray-day-3fff2c6ad822.jsonl"
        cls.rows = day.read(cls.path)

    def test_real_cold_tray_counters(self):
        result = day.check(self.rows)
        self.assertEqual(len(result), 7)
        self.assertEqual([r["wall_s"] for r in result], [0, 51, 622, 3626, 28847, 43239, 86513])
        self.assertIsNone(result[0]["mac_cpu_pct"])
        self.assertIsNone(result[0]["windows_cpu_pct"])
        self.assertAlmostEqual(result[-1]["mac_mib"], 22.5327)
        self.assertAlmostEqual(result[-1]["win_commit_mib"], 38.7383)
        self.assertAlmostEqual(result[-1]["mac_cpu_pct"], 0.004014)
        self.assertAlmostEqual(result[-1]["windows_cpu_pct"], 0.334495)
        self.assertGreater(result[-1]["elapsed_lower_s"], 86400)
        self.assertNotIn("key", result[-1])
        self.assertNotIn("voice", result[-1])

    def test_render_observation_is_not_a_first_press_or_a_latency(self):
        first = json.loads(self.path.with_name("tray-day-window-3fff2c6ad822.json").read_text(encoding="utf8"))
        observed = day.after_idle(self.rows, first)
        self.assertEqual(observed, {"elapsed_s_from_start": 86690, "members": 8, "one_sample_mib": 289.5523})
        for change in [
            lambda x: x.update(elapsed_ns=self.rows[-1]["mac"]["elapsed_ns"]),
            lambda x: x.update(members=7),
            lambda x: x.update(footprint_bytes=True),
            lambda x: x.update(window_title="fixture"),
            lambda x: x["counts"].update(renderer=0, other=4),
            lambda x: x["counts"].update(workspace=2, other=2),
        ]:
            bad = copy.deepcopy(first)
            change(bad)
            self.assertRaises(ValueError, day.after_idle, self.rows, bad)
        self.assertRaises(ValueError, day.after_idle, self.rows[:-1], first)

    def test_a_later_wall_clock_or_a_missing_endpoint_cannot_finish_the_day(self):
        self.assertRaises(ValueError, day.check, self.rows[:-1])
        new = copy.deepcopy(self.rows)
        new[-1]["mac"].update(lower_ns=day.DAY_NS, elapsed_ns=day.DAY_NS, awake_ns=day.DAY_NS)
        new[-1]["windows"].update(elapsed_ns=day.DAY_NS, clock_ns=day.DAY_NS)
        new[-1]["wall_s"] = 86400
        for host, field in (("mac", "lower_ns"), ("windows", "elapsed_ns"), ("windows", "clock_ns")):
            with self.subTest(source=host, counter=field):
                altered = copy.deepcopy(new)
                altered[-1][host][field] = day.DAY_NS - 1
                self.assertRaises(ValueError, day.check, altered)
        self.assertEqual(day.check(new)[-1]["elapsed_lower_s"], 86400)
        new[-1]["wall_s"] = 86399
        self.assertRaises(ValueError, day.check, new)

    def test_inventory_changes_gaps_and_extraneous_identifiers_are_rejected(self):
        for change in (
            lambda x: x[0]["mac"].update(cpu_ns=1),
            lambda x: x[2].update(wall_s=x[1]["wall_s"]),
            lambda x: x[2]["mac"].update(births=1, exits=1),
            lambda x: x[3]["mac"].update(helper_bytes=0),
            lambda x: x[4]["mac"].update(members=1),
            lambda x: x[5]["windows"].update(cpu_ns=0),
            lambda x: x[5]["mac"].update(awake_ns=x[5]["mac"]["elapsed_ns"] + 1_000_000_000),
            lambda x: x[6]["windows"].update(commit_bytes=True),
            lambda x: x[-1]["windows"].update(pid=123),
            lambda x: x[1].update(task="private"),
            lambda x: x.reverse(),
        ):
            rows = copy.deepcopy(self.rows)
            change(rows)
            with self.subTest(case=change.__code__.co_firstlineno), self.assertRaises(ValueError):
                day.check(rows)
