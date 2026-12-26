"""A broken build is never evidence that a state property was checked."""

from pathlib import Path
from subprocess import CompletedProcess
import tempfile
import unittest

from tools.check_mutations import CASES, MODELS, model_totals, mutate, witness


class Mutations(unittest.TestCase):
    def test_graph_totals_reject_missing_duplicate_or_incomplete_results(self):
        rows = [f"contract {name} states=3 transitions={n*3} alphabet={n} shortest_path_max=2 witnesses={mask:#x}"
                for name, (n, mask) in MODELS.items()]
        self.assertTrue({"practice", "standby-short", "standby-hour", "standby-night", "meter"} <= MODELS.keys())
        self.assertTrue({"standby", "soundcheck"} <= {c.file for c in CASES})
        total = sum(3*n for n, _ in MODELS.values())
        self.assertEqual(model_totals("\n".join(rows)), (3 * len(MODELS), total))
        for bad in (rows[1:], rows + rows[:1], ["contract unknown", *rows]):
            with self.assertRaises(ValueError):
                model_totals("\n".join(bad))
        for before, after in [("transitions=315", "transitions=314"), ("alphabet=105", "alphabet=0"),
                              ("transitions=315 alphabet=105", "transitions=270 alphabet=90"),
                              ("0x3fffff", "0x3ffffe"), ("0x3fffff", "0x7ffff"), ("0x7ffd", "0x3ffe"), ("path_max=2", "path_max=3")]:
            text = "\n".join(rows)
            self.assertIn(before, text)
            with self.subTest(change=after), self.assertRaises(ValueError):
                model_totals(text.replace(before, after, 1))

    def test_contract_report_matches_runtime_depth_counts_and_totals(self):
        lines = "\n".join(
            f"contract {name} states=3 transitions={n*3} alphabet={n} shortest_path_max=2 witnesses={mask:#x}"
            for name, (n, mask) in MODELS.items())
        rows = [f"| 检查 `{name}` | {n} | 3 | {n*3} | 2 |" for name, (n, _) in MODELS.items()]
        nodes, edges = model_totals(lines)
        total = f"合计 {nodes:,} 个状态、{edges:,} 次转换。"
        report = "\n".join([*rows, total])
        self.assertEqual(model_totals(lines, report), (nodes, edges))
        for stale in [report.replace(" | 2 |", " | 1 |", 1), report.replace(rows[-1], ""),
                      report.replace(rows[0], rows[1]), report.replace(total, "合计 0 个状态、0 次转换。"),
                      report.replace(" | 3 |", " | 4 |", 1)]:
            with self.assertRaises(ValueError):
                model_totals(lines, stale)

    def test_release_coverage_requires_both_workers_and_exact_faults(self):
        self.assertEqual(MODELS.get("meter-release"), (17, 0x7fff))
        rows = [f"contract {name} states=3 transitions={n*3} alphabet={n} shortest_path_max=2 witnesses={mask:#x}"
                for name, (n, mask) in MODELS.items()]
        row = next(r for r in rows if r.startswith("contract meter-release "))
        for change in ("", row + "\n" + row, row.replace("0x7fff", "0x7fbf"),
                       row.replace("transitions=51 alphabet=17", "transitions=48 alphabet=16")):
            with self.assertRaises(ValueError):
                model_totals("\n".join(rows).replace(row, change))
        faults = [f for f in CASES if f.file == "soundcheck/release"]
        self.assertEqual(len(faults), 4)
        self.assertEqual({f.trigger for f in faults},
                         {"Stop(Some(Busy))", "Hint(End(A))", "Hint(End(B))", "Response(Idle)"})
        for fault in faults:
            output = (f"test contracts::{fault.test} ... FAILED\n"
                      f'Error: "counterexample [] -> {fault.trigger}: {fault.violation}"\n'
                      "test result: FAILED. 0 passed; 1 failed;")
            result = CompletedProcess([], 101, output)
            self.assertIn(fault.trigger, witness(result, fault))
            for other in faults:
                if other != fault:
                    with self.assertRaises(ValueError):
                        witness(result, other)

    def test_requires_the_exact_contract_and_failing_reason(self):
        case = CASES[0]
        valid = (f"test contracts::{case.test} ... FAILED\n"
                 f'Error: "counterexample [Down] -> Repeat: {case.violation}"\n'
                 "test result: FAILED. 0 passed; 1 failed; 0 ignored;")
        self.assertTrue(witness(CompletedProcess([], 101, valid), case).startswith("counterexample"))
        for code, output in [(0, valid), (101, "error: failed to compile"),
                             (101, valid.replace(case.violation, "other bug")),
                             (101, valid.replace(case.test, "different_test")),
                             (101, valid.replace(case.violation, case.violation + "-different")),
                             (101, valid.replace("Error: ", "unrelated Error: ")), (101, valid + "\n" + valid),
                             (101, valid.replace(" ... FAILED", " ... ok"))]:
            with self.assertRaises(ValueError):
                witness(CompletedProcess([], code, output), case)

    def test_one_bad_meter_callback_cannot_stand_in_for_another(self):
        samples = [case for case in CASES if case.file == "soundcheck"]
        self.assertEqual(len(samples), 7)
        self.assertTrue({"(End(TooShort), Now)", "(End(TooLong), Now)", "(End(Together), Now)"} <=
                        {case.trigger for case in samples})
        self.assertEqual(len({case.trigger for case in samples if case.trigger}), len(samples))
        for case in samples:
            output = (f"test contracts::{case.test} ... FAILED\n"
                      f'Error: "counterexample [] -> {case.trigger}: {case.violation}"\n'
                      "test result: FAILED. 0 passed; 1 failed;")
            result = CompletedProcess([], 101, output)
            self.assertIn(case.trigger, witness(result, case))
            for other in samples:
                if other != case:
                    with self.assertRaisesRegex(ValueError, "wrong counterexample event"):
                        witness(result, other)

    def test_review_counterexamples_require_the_exact_prior_events(self):
        self.assertEqual(MODELS.get("peer-review"), (20, 0xffff))
        faults = [case for case in CASES if case.file == "peer"]
        self.assertEqual(len(faults), 10)
        self.assertTrue(all(fault.path and fault.trigger for fault in faults))
        self.assertEqual(len({(fault.path, fault.trigger) for fault in faults}), len(faults))
        for fault in faults:
            trace = f"counterexample [{fault.path}] -> {fault.trigger}: {fault.violation}"
            result = CompletedProcess([], 101, f"test contracts::{fault.test} ... FAILED\n"
                                      f'Error: "{trace}"\ntest result: FAILED. 0 passed; 1 failed;')
            self.assertEqual(witness(result, fault), trace)
            for other in faults:
                if other != fault:
                    with self.assertRaises(ValueError):
                        witness(result, other)
            result.stdout = result.stdout.replace(f"[{fault.path}]", "[Stop]")
            with self.assertRaisesRegex(ValueError, "wrong counterexample path"):
                witness(result, fault)

    def test_handoff_requires_each_intended_start_and_a_distinct_shortest_trace(self):
        self.assertEqual(MODELS.get("handoff"), (18, 0xffffff))
        lines = [f"contract {name} states=3 transitions={n*3} alphabet={n} shortest_path_max=2 witnesses={mask:#x}"
                 for name, (n, mask) in MODELS.items()]
        row = next(line for line in lines if line.startswith("contract handoff "))
        for changed in ("", row + "\n" + row, row.replace("0xffffff", "0xbfffff"),
                        row.replace("transitions=54 alphabet=18", "transitions=51 alphabet=17")):
            with self.assertRaises(ValueError):
                model_totals("\n".join(lines).replace(row, changed))
        faults = [f for f in CASES if f.file == "handoff"]
        self.assertEqual({(f.path, f.trigger) for f in faults}, {
            ("", "Bind(Empty)"), ("", "Bind(Zero)"), ("", "Restrict(Later)"),
            ("", "Restrict(AlreadyExpired)"), ("Bind(First)", "Accept(Retry)"),
            ("Bind(First)", "Accept(Other)"), ("Bind(Retry)", "Cancel"), ("Bind(First)", "Accept(First)"),
        })
        self.assertEqual(len(faults), 8)
        for fault in faults:
            output = (f"test contracts::{fault.test} ... FAILED\n"
                      f'Error: "counterexample [{fault.path}] -> {fault.trigger}: {fault.violation}"\n'
                      "test result: FAILED. 0 passed; 1 failed;")
            run = CompletedProcess([], 101, output)
            self.assertIn(fault.trigger, witness(run, fault))
            for other in faults:
                if other != fault:
                    with self.assertRaises(ValueError):
                        witness(run, other)
            run.stdout = output.replace(f"[{fault.path}]", "[Advance]")
            with self.assertRaisesRegex(ValueError, "wrong counterexample path"):
                witness(run, fault)

    def test_ci_runs_counterexamples_after_the_regular_check(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        command = "run: python -B tools/check_mutations.py"
        self.assertEqual(workflow.count(command), 1)
        self.assertLess(workflow.index("run: python -B tools/dev.py check"), workflow.index(command))
        self.assertIn("if: runner.os == 'Linux'\n        " + command, workflow)
        self.assertNotIn("continue-on-error", workflow)

    def test_restores_copy_on_exception_and_rejects_ambiguous_edit_points(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "example.rs"
            case = CASES[0]
            path.write_text(case.before, encoding="utf-8")
            with self.assertRaises(RuntimeError), mutate(path, case):
                self.assertEqual(path.read_text(encoding="utf-8"), case.after)
                raise RuntimeError("synthetic")
            self.assertEqual(path.read_text(encoding="utf-8"), case.before)
            for text in ["not present", case.before * 2]:
                path.write_text(text, encoding="utf-8")
                with self.assertRaises(ValueError), mutate(path, case):
                    self.fail("must not modify an ambiguous file")
                self.assertEqual(path.read_text(encoding="utf-8"), text)
