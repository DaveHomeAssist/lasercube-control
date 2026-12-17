"""python3 -m unittest tools/camwatch-match/test_camwatch_match.py (stdlib only)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(__file__))
import camwatch_match as cm  # noqa: E402

FIX = os.path.join(os.path.dirname(__file__), "fixtures")


class MatchFixture(unittest.TestCase):
    def setUp(self):
        self.v = cm.read_verdicts(os.path.join(FIX, "camwatch.jsonl"))
        self.s = cm.read_steps(os.path.join(FIX, "timeline.txt"))

    def test_offsets_and_baseline_lines(self):
        # camwatch's -05:00 stamps line up with the runner's UTC; the baseline event is skipped.
        self.assertEqual(len(self.v), 17)
        self.assertEqual(self.v[0][0], cm.parse_ts("2026-12-17T14:30:00Z"))

    def test_answer_lines_are_not_steps(self):
        self.assertEqual(len(self.s), 6)
        self.assertFalse(any("-> Yes" in m for _, m in self.s))
        self.assertAlmostEqual(self.s[-1][0] - self.s[0][0], 16.5)

    def test_per_step_verdicts(self):
        rows = cm.match(self.v, self.s)
        got = [(r["step"].split(" ")[0], r["cam"]) for r in rows]
        self.assertEqual(got, [("===", "DARK"), ("ok:", "LIGHT"), ("config", "LIGHT"),
                               ("BLACKOUT", "DARK"), ("ok:", "MIXED"), ("END:", "NO DATA")])
        self.assertEqual(rows[1]["peak"], 120)

    def test_no_data_outside_the_log(self):
        rows = cm.match([], self.s)
        self.assertTrue(all(r["cam"] == "NO DATA" for r in rows))

    def test_cli_markdown_and_csv(self):
        out = os.path.join(FIX, "..", "_test_out.csv")
        try:
            self.assertEqual(cm.main([os.path.join(FIX, "camwatch.jsonl"), os.path.join(FIX, "timeline.txt"),
                                      "--grep", "LASER ON", "--csv", out]), 0)
            with open(out, encoding="utf-8") as f:
                self.assertEqual(len(f.read().strip().splitlines()), 3)
        finally:
            if os.path.exists(out):
                os.remove(out)


if __name__ == "__main__":
    unittest.main()
