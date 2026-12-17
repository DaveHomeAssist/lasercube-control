#!/usr/bin/env python3
"""Record Nick's LaserCube webcam whenever a test is running.

Reads the MJPEG stream continuously, keeps a 30 s pre-roll in memory, and
starts an H.264 recording (ffmpeg) when any trigger fires:
  * a Taildrop file from Nick's PC landing in ~/Downloads named lc-test-start*
    (lc-test-stop* ends it early),
  * a flag file next to this script: rec.start / rec.stop,
  * the camwatch log on this Mac reporting real laser light.
Recording stops IDLE_STOP seconds after the last trigger. Each clip gets a
.csv of per-frame UTC times. Finished clips are copied to iCloud Drive
"LaserCube Recordings" so they open on any device.

Usage: python3 -I camrec.py   (runs until killed)
"""
from __future__ import annotations

import collections
import datetime as dt
import glob
import json
import os
import shutil
import subprocess
import sys
import threading
import time
import urllib.request

URL = "http://100.123.118.113:8770/stream"
HERE = os.path.dirname(os.path.abspath(__file__))
LOCAL = HERE
ICLOUD = os.path.expanduser("~/Library/Mobile Documents/com~apple~CloudDocs/LaserCube Recordings")
CAMLOG = os.path.expanduser("~/Code/_worktrees/lasercube-control/camwatch/tools/camwatch/out/camwatch.jsonl")
DOWNLOADS = os.path.expanduser("~/Downloads")
LOG = os.path.join(HERE, "rec.log")
PREROLL_S = 30
IDLE_STOP = 90
MAX_CLIP_S = 20 * 60
FPS = 2


def utc() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc)


def log(msg: str) -> None:
    line = f"{utc().strftime('%H:%M:%S')} {msg}"
    print(line, flush=True)
    with open(LOG, "a") as f:
        f.write(line + "\n")


class Stream(threading.Thread):
    """Reads JPEG frames from the MJPEG stream forever, reconnecting on errors."""

    def __init__(self) -> None:
        super().__init__(daemon=True)
        self.lock = threading.Lock()
        self.frames: collections.deque = collections.deque()
        self.listeners: list = []

    def run(self) -> None:
        while True:
            try:
                with urllib.request.urlopen(URL, timeout=10) as r:
                    buf = b""
                    while True:
                        chunk = r.read(65536)
                        if not chunk:
                            raise IOError("stream ended")
                        buf += chunk
                        while True:
                            a = buf.find(b"\xff\xd8")
                            if a < 0:
                                buf = buf[-1:]
                                break
                            b = buf.find(b"\xff\xd9", a + 2)
                            if b < 0:
                                buf = buf[a:]
                                break
                            self.push(buf[a:b + 2])
                            buf = buf[b + 2:]
            except Exception as e:  # noqa: BLE001
                log(f"stream error: {e}; reconnecting in 3 s")
                time.sleep(3)

    def push(self, jpg: bytes) -> None:
        now = utc()
        with self.lock:
            self.frames.append((now, jpg))
            while self.frames and (now - self.frames[0][0]).total_seconds() > PREROLL_S:
                self.frames.popleft()
            for fn in list(self.listeners):
                fn(now, jpg)


class Clip:
    def __init__(self, reason: str, fps: float = FPS) -> None:
        self.start = utc()
        stamp = self.start.strftime("%Y%m%d-%H%M%SZ")
        self.base = os.path.join(LOCAL, f"lasercube-{stamp}")
        self.mp4 = self.base + ".mp4"
        self.csv = open(self.base + ".csv", "w")
        self.csv.write("frame,utc\n")
        self.n = 0
        self.proc = subprocess.Popen(
            ["ffmpeg", "-loglevel", "error", "-y", "-f", "mjpeg", "-framerate", f"{fps:.2f}", "-i", "-",
             "-c:v", "libx264", "-preset", "veryfast", "-crf", "26", "-pix_fmt", "yuv420p",
             "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2", "-movflags", "+faststart", self.mp4],
            stdin=subprocess.PIPE)
        log(f"REC START {os.path.basename(self.mp4)} ({reason}, {fps:.1f} fps)")

    def write(self, ts: dt.datetime, jpg: bytes) -> None:
        try:
            self.proc.stdin.write(jpg)
            self.csv.write(f"{self.n},{ts.isoformat()}\n")
            self.n += 1
        except (BrokenPipeError, ValueError):
            pass

    def close(self) -> None:
        try:
            self.proc.stdin.close()
        except Exception:  # noqa: BLE001
            pass
        self.proc.wait(timeout=120)
        self.csv.close()
        secs = (utc() - self.start).total_seconds()
        for p in (self.mp4, self.base + ".csv"):
            try:
                shutil.copy2(p, ICLOUD)
            except Exception as e:  # noqa: BLE001
                log(f"iCloud copy failed for {os.path.basename(p)}: {e}")
        log(f"REC SAVED {os.path.basename(self.mp4)} {self.n} frames {secs:.0f}s -> iCloud Drive/LaserCube Recordings")


def measured_fps(s: "Stream") -> float:
    """Frame rate the camera is actually sending, from the pre-roll buffer."""
    with s.lock:
        fr = list(s.frames)
    if len(fr) < 4:
        return FPS
    span = (fr[-1][0] - fr[0][0]).total_seconds()
    return max(0.5, min(60.0, (len(fr) - 1) / span)) if span > 0 else FPS


def cam_light() -> bool:
    try:
        with open(CAMLOG, "rb") as f:
            f.seek(0, 2)
            f.seek(max(0, f.tell() - 4000))
            last = f.read().splitlines()[-1]
        if os.path.exists(os.path.join(HERE, "cam-trigger-off")):
            return False  # camwatch false positives (T17); Taildrop markers and rec.start still work
        d = json.loads(last)
        age = (utc() - dt.datetime.fromisoformat(d["ts"])).total_seconds()
        if age > 15 or d.get("verdict") != "LIGHT":
            return False
        det, pk = d.get("detail", ""), d.get("peak") or 0
        return det in ("fan", "flood", "glow") or (det == "dots" and pk >= 61) or (det == "beam" and pk >= 120)
    except Exception:  # noqa: BLE001
        return False


def take_flags(pattern: str) -> list[str]:
    hits = glob.glob(pattern)
    for h in hits:
        done = os.path.join(HERE, "flags-seen")
        os.makedirs(done, exist_ok=True)
        try:
            shutil.move(h, os.path.join(done, os.path.basename(h)))
        except Exception:  # noqa: BLE001
            pass
    return hits


def main() -> None:
    os.makedirs(ICLOUD, exist_ok=True)
    s = Stream()
    s.start()
    clip: Clip | None = None
    last_trigger = 0.0
    light_count = 0
    log("recorder up; waiting for a test")
    while True:
        time.sleep(1)
        reason = None
        stop = False
        if take_flags(os.path.join(DOWNLOADS, "lc-test-start*")):
            reason = "Nick's PC: test start"
        if take_flags(os.path.join(HERE, "rec.start")):
            reason = reason or "manual start"
        if take_flags(os.path.join(DOWNLOADS, "lc-test-stop*")) or take_flags(os.path.join(HERE, "rec.stop")):
            stop = True
        light_count = light_count + 1 if cam_light() else 0
        if light_count >= 2:
            reason = reason or "cam sees laser light"
        if reason:
            last_trigger = time.time()
            if clip is None:
                clip = Clip(reason, measured_fps(s))
                with s.lock:
                    for ts, jpg in list(s.frames):
                        clip.write(ts, jpg)
                    s.listeners.append(clip.write)
        if clip is not None:
            idle = time.time() - last_trigger
            too_long = (utc() - clip.start).total_seconds() > MAX_CLIP_S
            if stop or idle > IDLE_STOP or too_long:
                with s.lock:
                    s.listeners.remove(clip.write)
                old = clip
                clip = None
                threading.Thread(target=old.close, daemon=True).start()
                if too_long and not stop and idle <= IDLE_STOP:
                    clip = Clip("continuing (20 min clip limit)", measured_fps(s))
                    with s.lock:
                        s.listeners.append(clip.write)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(0)
