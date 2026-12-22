"""Converter export -> Laser Live import -> playback. Simulator only."""
import base64
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

import engine as e
import library

ROOT = Path(__file__).resolve().parents[2]
BIN = ROOT / "target" / "debug" / ("lasercube-control.exe" if os.name == "nt" else "lasercube-control")


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def sample_item():
    frames = []
    for i in range(2):
        frames.append(dict(points=[[i * 200, 0, 255, 0, 0, 1], [i * 200, 400, 0, 0, 0, 0]],
                           kept=1, warning=""))
    return dict(version=1, recipe=e.DEFAULT, start=0, end=200000, rate=10,
                source="0" * 64, frames=frames)


class RoundTrip(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not BIN.exists():
            raise unittest.SkipTest("build target/debug/lasercube-control first")
        cls.tmp = tempfile.TemporaryDirectory()
        cls.port = free_port()
        cls.osc = free_port()
        env = os.environ.copy()
        env["LASERCUBE_MEDIA_DIR"] = str(Path(cls.tmp.name) / "media")
        env["RUST_LOG"] = "warn"
        cls.proc = subprocess.Popen(
            [str(BIN), "serve", "--port", str(cls.port), "--osc-port", str(cls.osc),
             "--media-dir", env["LASERCUBE_MEDIA_DIR"]],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
        deadline = time.time() + 8
        while time.time() < deadline:
            try:
                cls.get("/api/state")
                return
            except Exception:
                time.sleep(0.05)
        raise RuntimeError("simulator did not start")

    @classmethod
    def tearDownClass(cls):
        if getattr(cls, "proc", None):
            cls.proc.send_signal(2)
            try:
                cls.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                cls.proc.kill()
        if getattr(cls, "tmp", None):
            cls.tmp.cleanup()

    @classmethod
    def url(cls, path):
        return f"http://127.0.0.1:{cls.port}{path}"

    @classmethod
    def get(cls, path):
        req = urllib.request.Request(cls.url(path), headers={"Host": f"127.0.0.1:{cls.port}"})
        with urllib.request.urlopen(req, timeout=2) as res:
            return json.loads(res.read().decode())

    @classmethod
    def post(cls, path, body, origin=True):
        data = json.dumps(body).encode()
        headers = {
            "Host": f"127.0.0.1:{cls.port}",
            "Content-Type": "application/json",
        }
        if origin:
            headers["Origin"] = f"http://127.0.0.1:{cls.port}"
        req = urllib.request.Request(cls.url(path), data=data, headers=headers, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=3) as res:
                return res.status, json.loads(res.read().decode())
        except urllib.error.HTTPError as err:
            raw = err.read().decode()
            try:
                parsed = json.loads(raw)
            except json.JSONDecodeError:
                parsed = {"error": raw}
            return err.code, parsed

    def test_export_import_play_and_reject(self):
        item = sample_item()
        dest = Path(self.tmp.name) / "round.llvclip"
        e.export_clip(dest, item, "round trip", "Loop")
        payload = {
            "action": "load",
            "files": [{"name": dest.name, "data": base64.b64encode(dest.read_bytes()).decode()}],
            "fps": 25,
        }
        status, state = self.post("/api/clip", payload)
        self.assertEqual(status, 200)
        self.assertEqual(state["clip"]["frames"], 2)
        self.assertEqual(state["clip"]["fps"], 10)
        self.assertEqual(state["output_state"], "disarmed")
        media = self.get("/api/media")
        self.assertEqual(len(media["items"]), 1)
        status, state = self.post("/api/clip", {"action": "play"})
        self.assertEqual(status, 200)
        self.assertEqual(state["pattern"], "clip")
        self.assertEqual(state["active_cue"], 10)
        self.assertEqual(state["output_state"], "disarmed")
        bad = {
            "action": "load",
            "files": [{"name": "bad.llvclip", "data": base64.b64encode(b"{nope").decode()}],
        }
        status, state = self.post("/api/clip", bad)
        self.assertEqual(status, 200)
        self.assertEqual(state["clip"]["frames"], 2)
        self.assertIn("rejected", (state.get("last_event") or "").lower())
        status, denied = self.post("/api/media", {"action": "load", "id": media["items"][0]["id"]}, origin=False)
        self.assertEqual(status, 403)

    def test_saved_previews_stay_out_of_the_engine_library_and_shows(self):
        # T217: same media folder, separate shelf.
        before = self.get("/api/media")
        shelf = library.Library(Path(self.tmp.name) / "media")
        id = shelf.save(sample_item(), "private", "Loop")
        after = self.get("/api/media")
        self.assertEqual((after["items"], after["used_bytes"]), (before["items"], before["used_bytes"]))
        for wrong in (id, id[:12]):
            status, _ = self.post("/api/cue_media", {"cue": 1, "media": wrong})
            self.assertEqual(status, 400)
        show = self.get("/api/show")
        show["cues"][0].update(pattern="media", media=dict(id=id, name="private"))
        status, _ = self.post("/api/show", show)
        self.assertEqual(status, 400)
        show["cues"][0]["media"]["id"] = id[:12]
        status, loaded = self.post("/api/show", show)
        self.assertEqual((status, loaded["show_missing_media"]), (200, ["private"]))
        self.assertEqual(len(shelf.items()), 1)


if __name__ == "__main__":
    unittest.main()
