"""Synthetic aggregate counters only. No app launch or native process queries."""
from pathlib import Path
import copy
import json
import unittest

from tools import tray_report as r


def fixture(platform):
    def row(i):
        win = platform == "windows"
        element = {"count": 1, "memory": 4 * r.MIB, "private_ws": r.MIB if win else None}
        return {"elapsed_ns": i * r.STEP, "awake_ns": i * r.STEP, "cpu_ns": i * 5_000_000,
                "members": 2, "started": 0, "exited": 0, "changed": False,
                "parts": {"tray": element, "other": dict(element)}}
    return [row(i) for i in range(25)]


class TrayReport(unittest.TestCase):
    def test_recorded_mac_intervals_include_every_attributed_xpc_process(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification"
        for stage, median, percent in (("fresh", 15.9076, 0.000504), ("window", 111.9586, 0.064943),
                                        ("window-steady", 111.8804, 0.003404)):
            workspace = stage != "fresh"
            path = root / f"tray-mac-3fff2c6ad822-{stage}.jsonl"
            values = r.load(path, "mac", window=workspace)
            self.assertEqual(values["member_range"], [8, 8] if workspace else [2, 2])
            self.assertAlmostEqual(values["memory_mib"][1], median)
            self.assertAlmostEqual(values["cpu_one_core_pct"], percent)
            self.assertEqual({"renderer", "gpu", "network"} <= set(values["roles"]), workspace)
            self.assertRaises(ValueError, r.load, path, "mac", window=not workspace)

    def test_role_substitution_must_fit_entering_and_exiting_counts(self):
        rows = fixture("mac")
        for i, row in enumerate(rows):
            row["members"] = 6
            row["parts"]["other"]["count"] = 5
            if i >= 2:
                row["started"] = row["exited"] = 1
                row["changed"] = i == 2
                row["parts"]["network"] = row["parts"].pop("other")
        self.assertRaises(ValueError, r.summarize, rows, "mac")

    def test_recorded_mac_return_has_released_the_web_workspace(self):
        path = Path(__file__).resolve().parents[1] / "docs/verification/tray-mac-3fff2c6ad822-closed.jsonl"
        result = r.load(path, "mac")
        self.assertEqual(result["roles"], ["other", "tray"])
        self.assertEqual(result["member_range"], [2, 2])
        self.assertAlmostEqual(result["memory_mib"][1], 16.7357)
        self.assertEqual(result["cpu_ms"], 0)

    def test_closed_windows_period_is_independent_of_the_first_menu_interaction(self):
        path = Path(__file__).resolve().parents[1] / "docs/verification/tray-win-3fff2c6ad822-closed.jsonl"
        result = r.load(path, "windows")
        self.assertEqual(result["roles"], ["tray"])
        self.assertEqual(result["member_range"], [1, 1])
        self.assertEqual(result["started"], 0)
        self.assertEqual(result["exited"], 0)
        self.assertAlmostEqual(result["memory_mib"][1], 39.2344)
        self.assertAlmostEqual(result["private_ws_mib"][1], 29.4727)
        self.assertAlmostEqual(result["cpu_ms"], 625)
        self.assertAlmostEqual(result["cpu_one_core_pct"], 0.520822)

    def test_windows_interaction_is_split_and_never_used_as_idle(self):
        path = Path(__file__).resolve().parents[1] / "docs/verification/tray-win-3fff2c6ad822-transition.jsonl"
        self.assertRaises(ValueError, r.load, path, "windows")
        self.assertRaises(ValueError, r.load, path, "windows", window=True)
        result = r.load(path, "windows", transition=True)
        self.assertEqual(result["scope"], "transition")
        self.assertEqual([result[part]["samples"] for part in ("before", "open", "after")], [14, 10, 1])
        self.assertAlmostEqual(result["first_minute"]["memory_mib"][1], 2.918)
        self.assertEqual(result["open"]["member_range"], [8, 8])
        self.assertAlmostEqual(result["open"]["private_ws_mib"][1], 183.418)
        self.assertAlmostEqual(result["open"]["cpu_one_core_pct"], 2.500106)
        self.assertIsNone(result["after"]["cpu_one_core_pct"])
        self.assertIsNone(result["after"]["cpu_ms"])
        rows = r.decode(path.read_bytes())
        self.assertRaises(ValueError, r.summarize, rows, "windows", transition=True, window=True)
        self.assertRaises(ValueError, r.summarize, fixture("windows"), "windows", transition=True)

    def test_cpu_uses_elapsed_process_time_and_memory_includes_all_roles(self):
        for platform in ("mac", "windows"):
            rows = fixture(platform)
            rows[5]["parts"]["other"]["memory"] += r.MIB
            result = r.summarize(rows, platform)
            self.assertEqual(result["member_range"], [2, 2])
            self.assertAlmostEqual(result["cpu_one_core_pct"], 0.1)
            self.assertEqual(result["memory_mib"], [8.0, 8.0, 9.0])
            self.assertEqual(result["private_ws_mib"], [2.0] * 3 if platform == "windows" else None)

    def test_open_workspace_cannot_pass_as_tray_only(self):
        rows = fixture("mac")
        self.assertRaises(ValueError, r.summarize, rows, "mac", window=True)
        for row in rows:
            row["parts"]["workspace"] = row["parts"].pop("other")
        self.assertRaises(ValueError, r.summarize, rows, "mac")
        self.assertEqual(r.summarize(rows, "mac", window=True)["scope"], "workspace")
        rows[-1]["members"] = 3
        rows[-1]["parts"]["workspace"]["count"] = 2
        self.assertRaises(ValueError, r.summarize, rows, "mac", window=True)

    def test_missing_private_working_set_is_never_zero_or_shared_rss(self):
        rows = fixture("windows")
        rows[4]["parts"]["other"]["private_ws"] = None
        self.assertIsNone(r.summarize(rows, "windows")["private_ws_mib"])
        for value in (True, 0, -1, 0.01, 2**64):
            rows[4]["parts"]["other"]["private_ws"] = value
            with self.assertRaises(ValueError):
                r.summarize(rows, "windows")

    def test_incomplete_replaced_or_unattributable_trees_fail_closed(self):
        base = fixture("mac")
        for change in (
            lambda x: x.pop(),
            lambda x: x[2].update(elapsed_ns=8 * r.STEP),
            lambda x: x[4].update(awake_ns=2 * r.STEP),
            lambda x: x[4].update(cpu_ns=1),
            lambda x: x[7].update(members=1),
            lambda x: x[2].update(started=1),
            lambda x: x[2].update(changed=0),
            lambda x: x[0].update(cpu_ns=1),
            lambda x: x[-1].update(elapsed_ns=121_000_000_000, awake_ns=121_000_000_000),
            lambda x: x[0]["parts"].pop("tray"),
            lambda x: x[5]["parts"].update(workspace=x[5]["parts"].pop("other")),
            lambda x: x[1]["parts"]["tray"].update(private_ws=5000),
            lambda x: x[1]["parts"]["other"].update(memory=0),
            lambda x: x[1]["parts"]["other"].update(title="fixture"),
            lambda x: x[7].update(path="fixture"),
            lambda x: x[0]["parts"].update(unspecified=x[0]["parts"].pop("other")),
        ):
            rows = copy.deepcopy(base)
            change(rows)
            with self.subTest(line=change.__code__.co_firstlineno), self.assertRaises(ValueError):
                r.summarize(rows, "mac")

    def test_member_turnover_preserves_exited_cpu_and_is_reported(self):
        rows = fixture("mac")
        for row in rows[8:]:
            row.update(members=1, exited=1)
            del row["parts"]["other"]
        rows[8]["changed"] = True
        result = r.summarize(rows, "mac")
        self.assertEqual(result["member_range"], [1, 2])
        self.assertEqual(result["exited"], 1)
        self.assertEqual(result["cpu_one_core_pct"], 0.1)
        rows[9]["exited"] = 0
        self.assertRaises(ValueError, r.summarize, rows, "mac")

    def test_no_implicit_plausible_default_or_free_text(self):
        self.assertRaises(ValueError, r.summarize, fixture("mac"), "other")
        valid = b"\n".join(json.dumps(v).encode() for v in fixture("mac"))
        self.assertEqual(len(r.decode(valid)), 25)
        for invalid in (valid + b"\n{}", b'{"members":1,"members":2}', b" " * 65537):
            self.assertRaises(ValueError, r.decode, invalid)
