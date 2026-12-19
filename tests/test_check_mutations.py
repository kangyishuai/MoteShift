"""A broken build is never evidence that a state property was checked."""

from pathlib import Path
from subprocess import CompletedProcess
import tempfile
import unittest

from tools.check_mutations import CASES, mutate, witness


class Mutations(unittest.TestCase):
    def test_requires_the_exact_contract_and_failing_reason(self):
        case = CASES[0]
        valid = (f"test contracts::{case.test} ... FAILED\n"
                 f'Error: "counterexample [Down] -> Repeat: {case.violation}"\n'
                 "test result: FAILED. 0 passed; 1 failed; 0 ignored;")
        self.assertTrue(witness(CompletedProcess([], 101, valid), case).startswith("counterexample"))
        for code, output in [(0, valid), (101, "error: failed to compile"),
                             (101, valid.replace(case.violation, "other bug")),
                             (101, valid.replace(case.test, "different_test"))]:
            with self.assertRaises(ValueError):
                witness(CompletedProcess([], code, output), case)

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
