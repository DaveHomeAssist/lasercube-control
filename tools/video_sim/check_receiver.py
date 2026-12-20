"""Build only the local mock C library, then exercise the receiver in a child."""
import os
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from unittest.mock import patch

from engine import DEFAULT, Session
from live import Stream, discover


def check():
    discovery = Session()
    try:
        discover(discovery)
        _, sources = discovery.events.get_nowait()
        assert sources == [["Test Composition", "A"], ["Test Composition", "B"]]
    finally:
        discovery.reap()
    session = Session()
    stream = Stream(session)
    # A revoked generation stops run() via PermissionError.
    def run():
        try:
            stream.run(DEFAULT, sources[1])
        except PermissionError:
            pass
    thread = threading.Thread(target=run)
    thread.start()
    rendered = 0
    try:
        until = time.monotonic()+7
        while thread.is_alive() and time.monotonic()<until:
            try:
                pair = stream.poll()
            except PermissionError:
                break
            if pair:
                rgb, frame = pair
                assert len(rgb)==320*180*3
                assert any(p[2] > 200 and p[5] for p in frame["points"])
                rendered += 1
            time.sleep(.005)
        assert stream.received == 12 and rendered >= 5, (stream.stats(),stream.error)
        assert stream.error and stream.output is None and stream.pending is None
        print("Mock receiver PASS",stream.received,"received",rendered,"reviewed, then blank")
    finally:
        session.close()
        thread.join(timeout=2)
        session.reap()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        mock = Path(directory).resolve() / "mock.so"
        subprocess.run(["cc","-dynamiclib" if sys.platform=="darwin" else "-shared","-fPIC",
                        str(Path(__file__).with_name("fake_receiver.c")),"-o",str(mock)],check=True)
        with patch.dict(os.environ, LASER_SIM_NDI_LIBRARY=str(mock)):
            check()
