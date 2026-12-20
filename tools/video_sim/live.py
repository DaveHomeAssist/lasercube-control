"""Newest-frame-only handoff. A disconnected generation cannot publish again."""
from collections import deque
import json
from pathlib import Path
import sys
import threading
import time
from engine import Converter, dimensions, encode, size
from receiver import HEADER

RECEIVER = [sys.executable, "-B", str(Path(__file__).with_name("receiver.py"))]
TTL = .250


def discover(s):
    p = s.spawn(RECEIVER)
    data, _ = p.communicate(timeout=5)
    if p.returncode:
        raise RuntimeError("Receiver unavailable. Check approved v6 runtime path.")
    s.publish("sources", json.loads(data))


class Stream:
    def __init__(self, session, clock=time.monotonic):
        self.s, self.clock = session, clock
        self.start = clock()
        self.last = self.shown = self.output = self.shape = self.pts = None
        self.pending = None
        self.fallbacks = self.processed = self.dropped = self.received = 0
        self.timings = deque(maxlen=250)
        self.signal = threading.Event()
        self.error = ""

    def fail(self, reason):
        with self.s.lock:
            self.error = self.error or reason
            self.output = self.pending = None
            self.s.close()
            self.signal.set()

    def check(self):
        now = self.clock()
        if ((self.last is None and now-self.start >= 6)
                or (self.last is not None and now-self.last >= TTL)
                or (self.shown is not None and now-self.shown >= TTL)):
            self.fail("Stale signal. Restart preview.")
        self.s.check()

    def offer(self, stamp, shape, pts, rgb):
        with self.s.lock:
            self.check()
            if self.shape and self.shape != shape:
                self.fail("Resolution changed. Restart preview.")
                return
            if self.clock()-stamp >= TTL or (self.last is not None and stamp <= self.last):
                self.dropped += 1
                return
            # Arrival time governs freshness even across sender restarts.
            if pts in (None, 2**63-1):
                pts = None
                self.fallbacks += 1
            elif self.pts is not None and pts <= self.pts:
                self.fallbacks += 1
            self.last, self.shape, self.pts = stamp, shape, pts
            self.received += 1
            self.dropped += self.pending is not None
            self.pending = stamp, rgb
            self.signal.set()

    def take(self):
        with self.s.lock:
            self.check()
            value, self.pending = self.pending, None
            self.signal.clear()
            return value

    def complete(self, stamp, rgb, frame, ms):
        with self.s.lock:
            self.check()
            if self.clock()-stamp >= TTL:
                self.dropped += 1
                return
            self.processed += 1
            self.shown = stamp
            self.timings.append(ms)
            self.output = rgb, frame

    def poll(self):
        with self.s.lock:
            self.check()
            value, self.output = self.output, None
            return value

    def stats(self):
        with self.s.lock:
            seconds = max(.001, self.clock()-self.start)
            timing = sorted(self.timings)
            p95 = timing[max(0,(len(timing)*95+99)//100-1)] if timing else 0
            age = (self.clock()-self.last)*1000 if self.last is not None else 0
            return (f"{self.shape}   in {self.received/seconds:.1f} fps   "
                    f"converted {self.processed/seconds:.1f} fps   dropped {self.dropped}   "
                    f"PTS fallback {self.fallbacks}   p95 {p95:.1f} ms   age {age:.0f} ms")

    def read(self, recipe, sender):
        try:
            w, h = size(recipe)
            if sender is None:
                start = self.clock()
                i = 0
                while True:
                    self.s.check()
                    x = i % (w-50)
                    row = bytes(x*3)+b"\xff\x80\x40"*50+bytes((w-x-50)*3)
                    rgb = bytes(w*3*40)+row*60+bytes(w*3*(h-100))
                    self.offer(self.clock(), (w,h), i, rgb)
                    i += 1
                    time.sleep(max(0, start+i/25-self.clock()))
            p = self.s.spawn(RECEIVER+[str(w)], True)
            p.stdin.write(encode(sender)+b"\n")
            p.stdin.flush()
            while True:
                raw = p.stdout.read(HEADER.size)
                if len(raw) != HEADER.size:
                    raise ValueError("Receiver ended. Verify sender, format and ≤1080p size.")
                stamp, sw, sh, pts = HEADER.unpack(raw)
                dimensions(sw, sh)
                rgb = p.stdout.read(w*h*3)
                if len(rgb) != w*h*3:
                    raise ValueError("Incomplete signal")
                self.offer(stamp/1e9, (sw,sh), pts, rgb)
        except Exception as exc:
            self.fail(str(exc))

    def run(self, recipe, sender):
        conv = Converter(self.s, recipe)
        reader = threading.Thread(target=self.read, args=(recipe, sender), daemon=True)
        reader.start()
        try:
            while True:
                self.signal.wait(.02)
                pair = self.take()
                if pair:
                    stamp, rgb = pair
                    before = self.clock()
                    frame = conv.frame(rgb)
                    self.complete(stamp, rgb, frame, (self.clock()-before)*1000)
        finally:
            self.s.close()
            reader.join(timeout=1)
