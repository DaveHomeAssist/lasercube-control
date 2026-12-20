import csv
import io
import tempfile
import unittest
from pathlib import Path

from compare import Clock, export, prepare
import engine as e
from test_video import fixture


class ComparisonTests(unittest.TestCase):
    def test_clock_and_step(self):
        clock = Clock(50, 25)
        clock.toggle(0)
        self.assertEqual(clock.tick(39_999_999), 0)
        self.assertEqual(clock.tick(40_000_000), 1)
        self.assertEqual(clock.tick(2_000_000_000), 0)
        clock.seek(-1)
        self.assertEqual(clock.tick(9_000_000_000), 49)
        clock.toggle(9_000_000_000)
        self.assertEqual(clock.tick(9_040_000_000), 0)

    def test_matched_telemetry(self):
        with tempfile.TemporaryDirectory() as temp:
            file = Path(temp)/"pair.mp4"
            fixture(file, "testsrc2=duration=2:size=320x180:rate=25")
            for width in (320, 640):
                session = e.Session()
                try:
                    prepare(session, file, 200000, 1800000, 25, dict(e.DEFAULT,width=width))
                    while not session.events.empty():
                        event = session.events.get()
                    self.assertEqual(event[0], "ready")
                    clip = event[1]
                    self.assertEqual(len(clip.frames), 40)
                    out = io.StringIO()
                    export(clip, out)
                    rows = list(csv.DictReader(io.StringIO(out.getvalue())))
                    self.assertEqual(len(rows),80)
                    for i,(rgb,a,b) in enumerate(clip.frames):
                        self.assertEqual(len(rgb), 320*180*3)
                        left,right = rows[i*2:i*2+2]
                        self.assertEqual(left["source_us"],right["source_us"])
                        self.assertEqual(int(left["source_us"]),200000+i*40000)
                        self.assertEqual((left["threshold"],right["threshold"]),("128","100"))
                        self.assertEqual(int(left["points"]),len(a["points"]))
                        self.assertEqual(int(right["points"]),len(b["points"]))
                finally:
                    session.reap()


if __name__ == "__main__":
    unittest.main()
