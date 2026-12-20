"""Offline comparison inspection without decoding, windows or a worker process."""
import csv
import io
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

import engine
from compare import Clip, export, Comparison, Clock, prepare


def sample(left, right):
    frames = [(b"", dict(kept=a, points=[]), dict(kept=b, points=[]))
              for a,b in zip(left, right, strict=True)]
    return Clip(Path("unused"), 0, 25, (engine.DEFAULT, engine.DEFAULT),
                frames, "source", "worker", "comparison")


class Review(unittest.TestCase):
    def test_baseline(self):
        old = [int(x) for x in "63222222224222222232222222222222222422222252252224"]
        clip = sample(old, [2]*50)
        out = io.StringIO()
        export(clip, out)
        rows = list(csv.DictReader(io.StringIO(out.getvalue())))
        self.assertEqual(len(rows), 100)
        changes = [int(row["frame"]) for row in rows[::2] if int(row["path_delta"])]
        self.assertEqual(changes, [1,2,3,11,12,19,20,36,37,43,44,46,47,50])
        self.assertEqual(rows[0]["path_delta"], "2")
        self.assertEqual([r["loop_seam"] for r in rows[:3]], ["1","1","0"])
        self.assertTrue(all(r["path_delta"]=="0" for r in rows[1::2]))
        self.assertTrue(all(r["worker_sha256"]=="worker" and
                            r["comparison_sha256"]=="comparison" for r in rows))
        self.assertEqual(clip.next_change(49), 0)
        self.assertEqual(clip.next_change(2), 10)

    def test_changed_worker_never_publishes_ready(self):
        session = Mock()
        decoder = Mock()
        decoder.stdout.read.return_value = b"rgb"
        decoder.wait.return_value = 0
        with patch("compare.e") as api:
            api.local.return_value = Path(__file__)
            api.samples.return_value = 1
            api.Converter.return_value.length = 3
            api.decoder.return_value = decoder
            api.fingerprint.side_effect = ["before", "source", "after"]
            with self.assertRaisesRegex(ValueError, "Worker changed"):
                prepare(session, Path(__file__), 0, 40000, 25, dict(width=320))
        session.publish.assert_called_once_with("progress", 1, 1)

    def test_no_changes(self):
        self.assertIsNone(sample([1],[2]).next_change(0))
        self.assertIsNone(sample([1,1],[3,3]).next_change(1))

    def test_second_panel_and_pause(self):
        ui = Comparison.__new__(Comparison)
        ui.clip = sample([1,1,1],[2,2,3])
        ui.clock = Clock(3,25)
        ui.clock.toggle(0)
        ui.science = False
        ui.next_change()
        self.assertEqual(ui.clock.index,0)
        ui.science = True
        ui.next_change()
        self.assertEqual(ui.clock.index,2)
        self.assertIsNone(ui.clock.anchor)


if __name__ == "__main__":
    unittest.main()
