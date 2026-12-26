"""Compare the same checks over the same Git objects, with no builds or pushes."""

import copy
import json
import math
from pathlib import Path
import tempfile
import unittest

from tools import repository_bench as bench
from tools.build_report import unique


class RepositoryBench(unittest.TestCase):
    def setUp(self):
        self.rows = [dict(side=s, mode=m, seconds=4.0 if s == "before" else 1.0,
                          processes=bench.process_count(s, m), **bench.WORK[m]) for s, m in bench.schedule(4)]

    def test_duration_alternation_and_process_counts_are_independently_checked(self):
        self.assertEqual([r["side"] for r in self.rows[::2]],
                         ["before", "after", "after", "before", "before", "after", "after", "before"])
        self.assertEqual([r["processes"] for r in self.rows[:4]], [441, 2741, 2, 137])
        self.assertEqual(bench.compare(self.rows, 4), {k: {"before_s": 4.0, "after_s": 1.0,
                        "reduction_pct": 75.0, "faster_pairs": 4} for k in ("staged", "history")})
        for bad in [self.rows[1:], self.rows + self.rows[:1], self.rows[2:] + self.rows[:2],
                    [dict(r, processes=1) for r in self.rows]]:
            with self.assertRaises(ValueError):
                bench.compare(bad, 4)
        for count in [True, 2, 11, 4.0]:
            with self.assertRaises(ValueError):
                bench.compare(self.rows, count)

    def test_even_consistent_omissions_and_broken_records_fail(self):
        for key, value in [("seconds", 0), ("seconds", math.inf), ("seconds", math.nan), ("seconds", True),
                           ("commits", 133), ("bytes", 0), ("files", 133), ("paths", 1), ("processes", False),
                           ("searches", 43897-134), ("order_digest", "0"*64), ("extra", 1)]:
            with self.subTest(key=key, value=value):
                altered = [dict(r, **{key: value}) if r["mode"] == "history" else r for r in self.rows]
                with self.assertRaises(ValueError):
                    bench.compare(altered, 4)
        example = dict(revision=bench.BASE, tools_sha256="a"*64, python="3.9.6", git="git version 2.54.0",
                       runs=self.rows, rounds=4, median=bench.compare(self.rows, 4))
        self.assertEqual(bench.verify(example), example["median"])
        for key in example:
            with self.assertRaises(ValueError):
                bench.verify({k: v for k, v in example.items() if k != key})
        for key, bad in [("python", "unknown"), ("git", ""), ("tools_sha256", "a"*63), ("revision", "0"*40)]:
            with self.assertRaises(ValueError):
                bench.verify(dict(example, **{key: bad}))
        changed = copy.deepcopy(example)
        changed["median"]["history"]["after_s"] = 1.2
        with self.assertRaises(ValueError):
            bench.verify(changed)

    def test_each_frozen_script_contributes_to_the_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for f in bench.FILES:
                (root / f).write_bytes(f.encode())
            actual = bench.snapshot(root)
            for f in bench.FILES:
                path = root / f
                path.write_bytes(b"changed")
                self.assertNotEqual(bench.snapshot(root), actual)
                path.unlink()
                with self.assertRaises(ValueError):
                    bench.snapshot(root)
                path.write_bytes(f.encode())
            self.assertEqual(bench.snapshot(root), actual)

    def test_report_from_fixed_public_tree_recomputes_both_medians(self):
        path = bench.TOOLS.parent / "docs/verification/repository-checks.json"
        result = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
        self.assertEqual(result["tools_sha256"], "6ef1f639d3d4229b4a2f7aedd870fd63f20f8555921eaeb65cfd836c6ba97490")
        self.assertEqual(result["rounds"], 4)
        stats = bench.verify(result)
        self.assertEqual(stats["staged"], dict(before_s=4.655961, after_s=0.410436,
                                               faster_pairs=4, reduction_pct=91.18))
        self.assertEqual(stats["history"], dict(before_s=30.257328, after_s=5.142641,
                                                faster_pairs=4, reduction_pct=83.0))
