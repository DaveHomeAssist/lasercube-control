#!/usr/bin/env python3
"""camwatch: read-only laser light detector for the LaserCube webcam stream.

Watches the MJPEG stream from the webcam on Nick's PC and says, once per
sample, whether laser light is visible: DARK, LIGHT (beam fan, dots or a
green flood), CAMERA MOVED (the view no longer matches the baseline) or
NO SIGNAL (no frame, or a black/blank frame).

The tool only ever GETs the stream. It never POSTs, never talks to the
laser, and has no way to switch anything on or off.

Stdlib only. JPEG decode needs ffmpeg on PATH:
    ffmpeg -i pipe:0 -vf scale=320:180 -f rawvideo -pix_fmt rgb24 pipe:1

How it decides:
  * A dark baseline is learned over the first few frames (or loaded from a
    saved file). Pixels that are bright green in nearly every baseline frame
    (the cube's always-on power LED, its glare and lens ghosts) go into a
    hot-spot mask and are ignored from then on.
  * Each frame is reduced to 320x180 and measured: green-dominant pixels
    outside the mask, pixels that got greener than the baseline ("green
    gain"), the frame-wide green cast, and a block-level comparison against
    the baseline that tells a moved camera from a lit room.
  * Around each hot spot an LED zone (wider for bigger hot spots) holds the
    light the cube's back-panel LEDs throw on nearby things: the surface under
    the cube, a second LED that lights when the E-stop box is armed, glints on
    cables, a hand reaching in. Compact blobs mostly inside it are logged as
    led_px and do not make a LIGHT verdict; beams leaving the cube still do.
  * Watch regions (--watch) cover a surface the beam lands on (the tower behind
    the cube). Their mean colour is compared with a rolling dark reference; the
    camera's own exposure and white-balance change (read off the rest of the
    frame) and any even brightening are taken out, and coloured light that is
    left (white, magenta, green, any colour) makes LIGHT(glow).
  * Exit codes for --once: 0 DARK, 1 LIGHT, 2 CAMERA MOVED or NO SIGNAL.
"""

from __future__ import annotations

import argparse
import base64
import io
import json
import math
import os
import shutil
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zlib
from collections import deque
from dataclasses import dataclass, field, fields, replace
from datetime import datetime, timezone

DEFAULT_URL = "http://100.123.118.113:8770/stream"
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
DEFAULT_OUT = os.path.join(SCRIPT_DIR, "out")
MAX_JPEG = 16 * 1024 * 1024
BASELINE_VERSION = 1

DARK, LIGHT, MOVED, NOSIG = "DARK", "LIGHT", "CAMERA MOVED", "NO SIGNAL"
EXIT_CODES = {DARK: 0, LIGHT: 1, MOVED: 2, NOSIG: 2}


# --------------------------------------------------------------------------
# Tunables
# --------------------------------------------------------------------------

@dataclass
class Cfg:
    width: int = 320
    height: int = 180
    block_w: int = 8            # motion grid: 40 x 20 blocks at 320x180
    block_h: int = 9
    # A pixel is "green-dominant" when G >= green_min and G - max(R, B) >= green_margin.
    green_min: int = 60
    green_margin: int = 30
    # A pixel has "green gain" when, against the baseline, G rose by >= up_min
    # and by at least up_margin more than R and B rose (catches green light
    # landing on orange wood or wicker, which never turns green-dominant).
    up_min: int = 30
    up_margin: int = 20
    # Hot-spot mask: green-dominant in >= hot_frac of baseline frames, grown by mask_grow px.
    hot_frac: float = 0.8
    mask_grow: int = 3
    max_mask_frac: float = 0.08   # a bigger mask suggests the baseline itself was lit
    # Light blobs. A blob's strength is its peak green excess: G - max(R, B) for
    # green-dominant pixels, or the green gain excess for pixels that got greener.
    min_blob: int = 3             # smaller connected blobs are sensor noise
    strong: int = 55              # weaker blobs are scene noise (dark frames peak at 30-50)
    near_px: int = 6              # ring around the mask where LED glow wanders
    near_frac: float = 0.75       # blobs mostly inside that ring are glow drift, not light
    light_px: int = 8             # strong light pixels above the baseline noise ceiling => LIGHT
    beam_px: int = 40             # a blob this big (or long and thin) is a beam, smaller ones are dots
    beam_long_px: int = 12        # "long and thin": at least this many px ...
    beam_elong: float = 4.0       # ... with a bounding box at least this elongated
    # LED zone: the cube's back-panel LEDs light up whatever is near them (the cube's
    # back face, the surface it stands on, cables, a hand reaching in). Around each
    # learned hot spot, a zone reaching led_reach * sqrt(hot spot px) analysis px
    # (about 32 px for the cube's 2900 px hot spot) holds that spill. A blob with
    # led_frac of its pixels in the zone that is compact (not beam-shaped, bounding
    # box at least led_fill full) and no bigger than the hot spot is LED light, not
    # laser light. 0 turns the zone off.
    led_reach: float = 0.6
    led_frac: float = 0.75
    led_fill: float = 0.25
    # Watch regions (--watch). The rest of the frame gives the camera's own exposure and
    # white-balance change since the reference; any change that brightens the region
    # evenly (haze, auto-exposure) is taken out too. What is left is light added in a
    # colour: LIGHT(glow) when one channel gained watch_chroma, or when the region's
    # brightness rose watch_luma more than the room's (white light on a grey surface).
    # The reference is the median of the DARK samples of the last roll_s seconds,
    # seeded from the baseline, so slow drift (daylight, a sun patch) moves it and a
    # fast rise does not. 2026-12-17 tower, 200x300 at 1280x720: laser off <= 11.6
    # (chroma) and 17.9 (luma); the 10% green step 20; colour balance 30 to 100.
    watch_chroma: float = 15.0
    watch_luma: float = 25.0
    roll_s: float = 120.0
    watch_hint_s: float = 300.0   # watch-only LIGHT this long: hint to re-learn if the laser is off
    abs_blob_px: int = 3000       # no usable baseline: one green blob this big => LIGHT (LED glow reaches ~1800)
    # Frame-wide green cast = mean G - (mean R + mean B) / 2
    flood_cast: float = 30.0      # absolute cast => LIGHT (flood) even without a baseline
    flood_delta: float = 12.0     # cast this far above the baseline cast => LIGHT (flood)
    # Camera moved: the whole view changed (block correlation below moved_ncc AND
    # more than moved_frac of blocks changed), or the view shifted as a whole.
    # A person filling part of the frame lowers the correlation but changes
    # only the blocks they cover, so it stays below moved_frac.
    moved_ncc: float = 0.6
    moved_frac: float = 0.45
    block_thr: float = 28.0       # gain-compensated block luma change that counts as "changed"
    shift_px: float = 8.0         # global shift (analysis px, x6 for 1080p) that counts as moved
    shift_fit: float = 1.15       # ... only if it explains the change: SAD at 0 / SAD at the shift
    # No signal
    blank_luma: float = 4.0
    blank_std: float = 3.0

    @property
    def npx(self) -> int:
        return self.width * self.height


class FrameError(Exception):
    """No usable frame (network, HTTP, stream format or decode problem)."""


# --------------------------------------------------------------------------
# Frame grabbing (read-only HTTP GET)
# --------------------------------------------------------------------------

def _read_exact(fp, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        chunk = fp.read(n - len(buf))
        if not chunk:
            raise FrameError(f"stream ended after {len(buf)} of {n} JPEG bytes")
        buf += chunk
    return bytes(buf)


def _scan_to_eoi(fp, buf: bytearray, limit: int = MAX_JPEG) -> bytes:
    """Read until a JPEG end-of-image marker follows the start-of-image marker."""
    while True:
        soi = buf.find(b"\xff\xd8")
        if soi >= 0:
            eoi = buf.find(b"\xff\xd9", soi + 2)
            if eoi >= 0:
                return bytes(buf[soi:eoi + 2])
        if len(buf) > limit:
            raise FrameError("no complete JPEG within the size limit")
        chunk = fp.read(65536)
        if not chunk:
            raise FrameError("stream ended inside a JPEG")
        buf += chunk


def read_mjpeg_frame(fp, limit: int = MAX_JPEG) -> bytes:
    """Read the next JPEG from a multipart/x-mixed-replace body."""
    length = None
    in_headers = False
    while True:
        line = fp.readline(8192)
        if not line:
            raise FrameError("stream ended before a frame")
        soi = line.find(b"\xff\xd8")
        if soi >= 0 and not line[:soi].strip(b"\r\n\t -"):
            return _scan_to_eoi(fp, bytearray(line[soi:]), limit)  # part without headers
        s = line.strip()
        if not s:
            if in_headers:
                break
            continue
        in_headers = True
        if s.startswith(b"--"):
            length = None
            continue
        key, _, val = s.partition(b":")
        if key.strip().lower() == b"content-length":
            try:
                length = int(val.strip())
            except ValueError:
                length = None
    if length and 0 < length <= limit:
        data = _read_exact(fp, length)
        if data.startswith(b"\xff\xd8"):
            return data
        return _scan_to_eoi(fp, bytearray(data), limit)
    return _scan_to_eoi(fp, bytearray(), limit)


def fetch_jpeg(url: str, timeout: float = 8.0) -> bytes:
    """GET one JPEG from an MJPEG stream URL or a single-image URL."""
    req = urllib.request.Request(url, headers={"User-Agent": "camwatch/1 (read-only)"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            ctype = (resp.headers.get("Content-Type") or "").lower()
            if ctype.startswith("multipart/"):
                return read_mjpeg_frame(resp)
            data = resp.read(MAX_JPEG)
    except FrameError:
        raise
    except (urllib.error.URLError, OSError, ValueError) as e:
        raise FrameError(f"fetch failed: {e}") from e
    soi = data.find(b"\xff\xd8")
    if soi < 0:
        raise FrameError(f"not a JPEG ({ctype or 'no content type'})")
    return data[soi:]


def decode_jpeg(jpeg: bytes, cfg: Cfg) -> bytes:
    """Decode and downscale a JPEG to packed RGB24 via ffmpeg."""
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        raise FrameError("ffmpeg not found on PATH (needed for JPEG decode)")
    cmd = [ffmpeg, "-hide_banner", "-loglevel", "error", "-i", "pipe:0",
           "-frames:v", "1", "-vf", f"scale={cfg.width}:{cfg.height}",
           "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]
    try:
        p = subprocess.run(cmd, input=jpeg, capture_output=True, timeout=20)
    except subprocess.TimeoutExpired as e:
        raise FrameError("ffmpeg decode timed out") from e
    want = cfg.npx * 3
    if p.returncode != 0 or len(p.stdout) < want:
        err = p.stderr.decode("utf-8", "replace").strip().splitlines()
        raise FrameError(f"decode failed: {err[-1] if err else 'short output'}")
    return p.stdout[:want]


def write_jpeg(rgb: bytes, path: str, cfg: Cfg) -> bool:
    """Encode packed RGB24 to a JPEG file via ffmpeg (best effort)."""
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return False
    cmd = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo",
           "-pix_fmt", "rgb24", "-s", f"{cfg.width}x{cfg.height}", "-i", "pipe:0",
           "-frames:v", "1", "-q:v", "3", path]
    try:
        return subprocess.run(cmd, input=bytes(rgb), capture_output=True, timeout=20).returncode == 0
    except subprocess.TimeoutExpired:
        return False


# --------------------------------------------------------------------------
# Image measures (pure Python on 320x180 RGB24)
# --------------------------------------------------------------------------

def channels(rgb: bytes):
    return rgb[0::3], rgb[1::3], rgb[2::3]


def luma_of(r: bytes, g: bytes, b: bytes) -> bytes:
    return bytes((77 * rr + 150 * gg + 29 * bb) >> 8 for rr, gg, bb in zip(r, g, b))


def block_means(luma: bytes, cfg: Cfg, bw: int = 0, bh: int = 0) -> list[float]:
    w, bw, bh = cfg.width, bw or cfg.block_w, bh or cfg.block_h
    nbx, nby = w // bw, cfg.height // bh
    out = [0.0] * (nbx * nby)
    for y in range(nby * bh):
        row = luma[y * w:(y + 1) * w]
        base = (y // bh) * nbx
        for i in range(nbx):
            out[base + i] += sum(row[i * bw:(i + 1) * bw])
    n = bw * bh
    return [v / n for v in out]


def compare_blocks(cur: list[float], ref: list[float], thr: float) -> tuple[float, float]:
    """Normalised correlation and gain-compensated changed fraction of two block grids.
    The exposure gain is the median block ratio, so a bright person covering part
    of the view does not make every other block look changed."""
    n = len(cur)
    mc, mr = sum(cur) / n, sum(ref) / n
    dc = [x - mc for x in cur]
    dr = [x - mr for x in ref]
    sab = sum(x * y for x, y in zip(dc, dr))
    saa = sum(x * x for x in dc)
    sbb = sum(y * y for y in dr)
    ncc = sab / math.sqrt(saa * sbb) if saa > 1e-6 and sbb > 1e-6 else 0.0
    ratios = sorted(x / y for x, y in zip(cur, ref) if y > 8)
    gain = ratios[len(ratios) // 2] if ratios else (mc / mr if mr > 1e-6 else 1.0)
    changed = sum(1 for x, y in zip(cur, ref) if abs(x - y * gain) > thr) / n
    return ncc, changed


SHIFT_CELL = 4   # shift search grid: 4x4 px cells (80x45 at 320x180)


def _sad(a: list[float], b: list[float], w: int, h: int, dx: int, dy: int, step: int = 1) -> float:
    """Zero-mean mean absolute difference of a[y][x] vs b[y+dy][x+dx] over the overlap."""
    x0, x1 = max(0, -dx), min(w, w - dx)
    y0, y1 = max(0, -dy), min(h, h - dy)
    if x1 - x0 < w // 2 or y1 - y0 < h // 2:
        return float("inf")
    ra, rb = [], []
    for y in range(y0, y1, step):
        ra.extend(a[y * w + x0:y * w + x1:step])
        rb.extend(b[(y + dy) * w + x0 + dx:(y + dy) * w + x1 + dx:step])
    n = len(ra)
    off = (sum(rb) - sum(ra)) / n
    return sum(abs(x + off - y) for x, y in zip(ra, rb)) / n


def estimate_shift(cur: list[float], ref: list[float], cfg: Cfg) -> tuple[int, int, float]:
    """Global translation of the view vs the baseline, in analysis px, and how much
    better the shifted match is than the unshifted one (SAD ratio, >= 1)."""
    w, h = cfg.width // SHIFT_CELL, cfg.height // SHIFT_CELL
    rx, ry = 10, 6
    sad0 = _sad(cur, ref, w, h, 0, 0)
    best = (sad0, 0, 0)
    for dy in range(-ry, ry + 1, 2):
        for dx in range(-rx, rx + 1, 2):
            if dx or dy:
                v = _sad(cur, ref, w, h, dx, dy, 2)
                if v < best[0]:
                    best = (v, dx, dy)
    _, cx, cy = best
    best = (sad0, 0, 0)
    for dy in range(cy - 1, cy + 2):
        for dx in range(cx - 1, cx + 2):
            v = sad0 if (dx, dy) == (0, 0) else _sad(cur, ref, w, h, dx, dy)
            if v < best[0]:
                best = (v, dx, dy)
    v, dx, dy = best
    fit = sad0 / v if v > 1e-6 else 1.0
    return dx * SHIFT_CELL, dy * SHIFT_CELL, fit


def green_dom_map(r: bytes, g: bytes, b: bytes, cfg: Cfg) -> bytearray:
    gmin, gm = cfg.green_min, cfg.green_margin
    return bytearray(1 if gg >= gmin and gg - (rr if rr > bb else bb) >= gm else 0
                     for rr, gg, bb in zip(r, g, b))


def light_map(r, g, b, gdom: bytearray, base, mask: bytearray, cfg: Cfg) -> tuple[bytearray, int]:
    """Strength map (0 = no light) of pixels outside the mask that are green-dominant
    or got greener than the baseline. Also returns the count of green-gain-only pixels."""
    br, bg, bb_ = base
    umin, umar = cfg.up_min, cfg.up_margin
    out = bytearray(len(gdom))
    ups = 0
    for i, (rr, gg, bbv, r0, g0, b0) in enumerate(zip(r, g, b, br, bg, bb_)):
        if mask[i]:
            continue
        s = 0
        if gdom[i]:
            s = gg - (rr if rr > bbv else bbv)
        dg = gg - g0
        if dg >= umin:
            dr = rr - r0
            db = bbv - b0
            other = dr if dr > db else db
            up = dg - (other if other > 0 else 0)
            if up >= umar:
                if not s:
                    ups += 1
                if up > s:
                    s = up
        if s:
            out[i] = s if s < 255 else 255
    return out, ups


@dataclass
class Blob:
    area: int
    x0: int
    y0: int
    x1: int
    y1: int
    touches_mask: bool
    peak: int = 0       # highest strength value in the blob
    near: int = 0       # pixels inside the glow ring around the mask
    pixels: list = field(default_factory=list, repr=False)

    @property
    def elongation(self) -> float:
        w, h = self.x1 - self.x0 + 1, self.y1 - self.y0 + 1
        return max(w, h) / max(1, min(w, h))

    @property
    def fill(self) -> float:
        """Share of the bounding box the blob covers (low for fans and scattered spots)."""
        return self.area / ((self.x1 - self.x0 + 1) * (self.y1 - self.y0 + 1))


def beam_shaped(area: int, elongation: float, cfg: "Cfg") -> bool:
    """Long and thin: a beam or line, whatever its size."""
    return area >= cfg.beam_long_px and elongation >= cfg.beam_elong


def _nonzero(m: bytearray):
    """Indices of non-zero bytes, fast for sparse maps."""
    nz = m.translate(_NZ_TABLE)
    i = nz.find(1)
    while i >= 0:
        yield i
        i = nz.find(1, i + 1)


_NZ_TABLE = bytes([0] + [1] * 255)


def find_blobs(m: bytearray, cfg: Cfg, mask: bytearray | None = None,
               near: bytearray | None = None) -> list[Blob]:
    """8-connected components of the non-zero pixels of a map, largest first."""
    w, h = cfg.width, cfg.height
    seen = bytearray(len(m))
    blobs = []
    for i in _nonzero(m):
        if not seen[i]:
            seen[i] = 1
            stack = [i]
            pix = []
            area, x0, y0, x1, y1, touch, peak, nn = 0, w, h, -1, -1, False, 0, 0
            while stack:
                p = stack.pop()
                pix.append(p)
                area += 1
                if m[p] > peak:
                    peak = m[p]
                if near is not None and near[p]:
                    nn += 1
                py, px = divmod(p, w)
                if px < x0: x0 = px
                if px > x1: x1 = px
                if py < y0: y0 = py
                if py > y1: y1 = py
                for ny in (py - 1, py, py + 1):
                    if ny < 0 or ny >= h:
                        continue
                    row = ny * w
                    for nx in (px - 1, px, px + 1):
                        if nx < 0 or nx >= w:
                            continue
                        q = row + nx
                        if mask is not None and mask[q]:
                            touch = True
                        if m[q] and not seen[q]:
                            seen[q] = 1
                            stack.append(q)
            blobs.append(Blob(area, x0, y0, x1, y1, touch, peak, nn, pix))
    blobs.sort(key=lambda b: -b.area)
    return blobs


def grow_mask(mask: bytearray, radius: int, cfg: Cfg) -> bytearray:
    if radius <= 0:
        return bytearray(mask)
    w, h = cfg.width, cfg.height
    out = bytearray(len(mask))
    i = mask.find(1)
    while i >= 0:
        y, x = divmod(i, w)
        for ny in range(max(0, y - radius), min(h, y + radius + 1)):
            row = ny * w
            out[row + max(0, x - radius):row + min(w, x + radius + 1)] = \
                b"\x01" * (min(w, x + radius + 1) - max(0, x - radius))
        i = mask.find(1, i + 1)
    return out


def map_or(a: bytes, b: bytes) -> bytearray:
    """Union of two 0/1 maps of the same size."""
    return bytearray((int.from_bytes(a, "big") | int.from_bytes(b, "big")).to_bytes(len(a), "big"))


def map_andnot(a: bytes, b: bytes) -> bytearray:
    """Pixels set in a and not in b (0/1 maps of the same size)."""
    return bytearray((int.from_bytes(a, "big") & ~int.from_bytes(b, "big")).to_bytes(len(a), "big"))


def led_zone(mask: bytearray, cfg: Cfg) -> tuple[bytearray, list[dict]]:
    """Zone around each hot spot of the mask where its LED light spills: every pixel
    within led_reach * sqrt(spot px) (square distance) of the spot, the spot excluded.
    A big glowing hot spot (the cube's back panel) gets a wide zone, a small one (a
    green speck on the floor) about the width of the glow ring. Returns the zone and
    a list of the hot spots with their reach."""
    w, h = cfg.width, cfg.height
    zone = bytearray(cfg.npx)
    spots: list[dict] = []
    if cfg.led_reach <= 0 or not any(mask):
        return zone, spots
    for c in find_blobs(mask, cfg):
        reach = int(round(cfg.led_reach * math.sqrt(c.area)))
        spots.append({"px": c.area, "reach": reach, "box": [c.x0, c.y0, c.x1, c.y1]})
        if reach <= 0:
            continue
        # Growing the spot's edge pixels covers the whole grown spot (any point within
        # the reach of an inner pixel is also within it of the last edge pixel on the way).
        edge = bytearray(cfg.npx)
        for p in c.pixels:
            y, x = divmod(p, w)
            if x in (0, w - 1) or y in (0, h - 1) or not all(
                    mask[q] for q in (p - w - 1, p - w, p - w + 1, p - 1, p + 1,
                                      p + w - 1, p + w, p + w + 1)):
                edge[p] = 1
        zone = map_or(zone, grow_mask(edge, reach, cfg))
    return map_andnot(zone, mask), spots


def frame_stats(rgb: bytes, cfg: Cfg) -> dict:
    r, g, b = channels(rgb)
    n = cfg.npx
    mr, mg, mb = sum(r) / n, sum(g) / n, sum(b) / n
    luma = luma_of(r, g, b)
    ml = sum(luma) / n
    var = sum(v * v for v in luma) / n - ml * ml
    return {"r": r, "g": g, "b": b, "luma": luma, "mean_rgb": (mr, mg, mb),
            "luma_mean": ml, "luma_std": math.sqrt(max(0.0, var)),
            "cast": mg - (mr + mb) / 2.0}


# --------------------------------------------------------------------------
# Baseline
# --------------------------------------------------------------------------

def _pack(data: bytes) -> str:
    return base64.b64encode(zlib.compress(bytes(data), 9)).decode("ascii")


def _unpack(text: str) -> bytes:
    return zlib.decompress(base64.b64decode(text))


class Baseline:
    def __init__(self, cfg: Cfg, rgb: bytes, mask: bytearray, *, cast: float, luma: float,
                 noise_max: int = 0, noise_mean: float = 0.0, stability: float = 1.0,
                 frames: int = 0, created: str = "", source: str = "", warnings=None):
        self.cfg = cfg
        self.rgb = bytes(rgb)
        self.mask = bytearray(mask)
        self.cast = cast
        self.luma = luma
        self.noise_max = noise_max
        self.noise_mean = noise_mean
        self.stability = stability
        self.frames = frames
        self.created = created or now_iso()
        self.source = source
        self.warnings = list(warnings or [])
        r, g, b = channels(self.rgb)
        self.chan = (r, g, b)
        lum = luma_of(r, g, b)
        self.blocks = block_means(lum, cfg)
        self.small = block_means(lum, cfg, SHIFT_CELL, SHIFT_CELL)
        ring = grow_mask(self.mask, cfg.near_px, cfg)
        self.near = bytearray(1 if ring[i] and not self.mask[i] else 0 for i in range(cfg.npx))
        # The LED zone is derived from the mask and the current options, never stored.
        self.zone, self.led_spots = led_zone(self.mask, cfg)
        self.led_max = max((s["px"] for s in self.led_spots), default=0)

    @property
    def mask_px(self) -> int:
        return sum(self.mask)

    @property
    def zone_px(self) -> int:
        return sum(self.zone)

    @classmethod
    def build(cls, frames: list[bytes], cfg: Cfg, source: str = "") -> "Baseline":
        if not frames:
            raise ValueError("no frames to learn a baseline from")
        k = len(frames)
        if k == 1:
            med = bytes(frames[0])
        else:
            mid = k // 2
            med = bytes(sorted(vals)[mid] for vals in zip(*frames))
        need = max(1, math.ceil(cfg.hot_frac * k))
        counts = bytearray(cfg.npx)
        stats = []
        for fr in frames:
            st = frame_stats(fr, cfg)
            stats.append(st)
            gd = green_dom_map(st["r"], st["g"], st["b"], cfg)
            for i in range(cfg.npx):
                if gd[i]:
                    counts[i] += 1
        hot = bytearray(1 if c >= need else 0 for c in counts)
        mask = grow_mask(hot, cfg.mask_grow, cfg)
        mst = frame_stats(med, cfg)
        bl = cls(cfg, med, mask, cast=sum(s["cast"] for s in stats) / k,
                 luma=mst["luma_mean"], frames=k, source=source)
        # Noise ceiling and stability: measure each learning frame against the result.
        noise, nccs = [], []
        for fr in frames:
            m = analyze(fr, cfg, bl)
            noise.append(m["light_px"])
            nccs.append(m["ncc"])
        bl.noise_max = max(noise)
        bl.noise_mean = sum(noise) / k
        bl.stability = min(nccs)
        mask_frac = bl.mask_px / cfg.npx
        if mask_frac > cfg.max_mask_frac:
            bl.warnings.append(f"hot-spot mask covers {mask_frac:.1%} of the frame: "
                               "the baseline may have been learned with laser light on")
        if bl.cast >= cfg.flood_cast:
            bl.warnings.append(f"baseline green cast {bl.cast:.1f} is flood-level: laser may be on")
        if bl.stability < cfg.moved_ncc:
            bl.warnings.append(f"learning frames disagree (min ncc {bl.stability:.2f}): "
                               "camera or scene moved while learning")
        return bl

    def to_json(self) -> dict:
        return {"version": BASELINE_VERSION, "width": self.cfg.width, "height": self.cfg.height,
                "created": self.created, "source": self.source, "frames": self.frames,
                "cast": round(self.cast, 3), "luma": round(self.luma, 3),
                "noise_max": self.noise_max, "noise_mean": round(self.noise_mean, 3),
                "stability": round(self.stability, 4), "mask_px": self.mask_px,
                "led_zone_px": self.zone_px,   # informational: recomputed from the mask on load
                "warnings": self.warnings,
                "rgb_zb64": _pack(self.rgb), "mask_zb64": _pack(self.mask)}

    @classmethod
    def from_json(cls, d: dict, cfg: Cfg) -> "Baseline":
        if d.get("version") != BASELINE_VERSION:
            raise ValueError(f"unsupported baseline version {d.get('version')}")
        if (d.get("width"), d.get("height")) != (cfg.width, cfg.height):
            raise ValueError(f"baseline is {d.get('width')}x{d.get('height')}, "
                             f"analysis size is {cfg.width}x{cfg.height}")
        rgb, mask = _unpack(d["rgb_zb64"]), bytearray(_unpack(d["mask_zb64"]))
        if len(rgb) != cfg.npx * 3 or len(mask) != cfg.npx:
            raise ValueError("baseline data has the wrong size")
        return cls(cfg, rgb, mask, cast=float(d["cast"]), luma=float(d["luma"]),
                   noise_max=int(d.get("noise_max", 0)), noise_mean=float(d.get("noise_mean", 0.0)),
                   stability=float(d.get("stability", 1.0)), frames=int(d.get("frames", 0)),
                   created=d.get("created", ""), source=d.get("source", ""),
                   warnings=d.get("warnings", []))

    def save(self, path: str) -> None:
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        tmp = path + ".tmp"
        with open(tmp, "w") as f:
            json.dump(self.to_json(), f)
        os.replace(tmp, path)
        self.save_preview(os.path.splitext(path)[0] + "_mask.jpg")

    def save_preview(self, path: str) -> bool:
        """Baseline image with the hot-spot mask in magenta, the glow ring tinted pink
        and the LED zone tinted blue."""
        img = bytearray(self.rgb)
        for i in range(self.cfg.npx):
            if self.mask[i]:
                img[3 * i:3 * i + 3] = b"\xff\x00\xff"
            elif self.near[i]:
                img[3 * i] = min(255, img[3 * i] + 70)
                img[3 * i + 2] = min(255, img[3 * i + 2] + 70)
            elif self.zone[i]:
                img[3 * i + 2] = min(255, img[3 * i + 2] + 80)
        return write_jpeg(img, path, self.cfg)

    @classmethod
    def load(cls, path: str, cfg: Cfg) -> "Baseline":
        with open(path) as f:
            return cls.from_json(json.load(f), cfg)


# --------------------------------------------------------------------------
# Analysis and verdict
# --------------------------------------------------------------------------

@dataclass
class Roi:
    """A region of interest: source-frame box and the matching analysis-grid box."""
    name: str
    src: tuple            # x, y, w, h as given (source pixels or 0-1 fractions)
    x0: int
    y0: int
    x1: int               # exclusive
    y1: int               # exclusive

    def indices(self, cfg: Cfg):
        w = cfg.width
        for y in range(self.y0, self.y1):
            yield from range(y * w + self.x0, y * w + self.x1)


def parse_rois(specs: list[str] | None, frame_size: str, cfg: Cfg) -> list[Roi]:
    """Parse '[name=]x,y,w,h' items (repeatable, or ';'-separated). Values are pixels of
    the source frame (frame_size, default 1920x1080) or, when all are <= 1, fractions."""
    if not specs:
        return []
    try:
        fw, fh = (int(v) for v in frame_size.lower().split("x"))
    except ValueError as e:
        raise ValueError(f"bad --frame-size {frame_size!r} (want WxH)") from e
    rois = []
    for spec in specs:
        for item in filter(None, (t.strip() for t in spec.split(";"))):
            name, _, box = item.rpartition("=")
            try:
                x, y, w, h = (float(v) for v in box.split(","))
            except ValueError as e:
                raise ValueError(f"bad --roi {item!r} (want [name=]x,y,w,h)") from e
            if w <= 0 or h <= 0:
                raise ValueError(f"bad --roi {item!r}: width and height must be > 0")
            sx, sy = (1.0, 1.0) if max(x, y, w, h) <= 1.0 else (fw, fh)
            ax0 = max(0, min(cfg.width - 1, int(x / sx * cfg.width)))
            ay0 = max(0, min(cfg.height - 1, int(y / sy * cfg.height)))
            ax1 = max(ax0 + 1, min(cfg.width, math.ceil((x + w) / sx * cfg.width)))
            ay1 = max(ay0 + 1, min(cfg.height, math.ceil((y + h) / sy * cfg.height)))
            src = tuple(int(v) if v == int(v) else v for v in (x, y, w, h))
            rois.append(Roi(name or f"roi{len(rois) + 1}", src, ax0, ay0, ax1, ay1))
    return rois


def region_map(regions: list[Roi], cfg: Cfg) -> bytearray | None:
    """0/1 map of the union of some boxes (None when there are none)."""
    if not regions:
        return None
    out = bytearray(cfg.npx)
    for ro in regions:
        for y in range(ro.y0, ro.y1):
            out[y * cfg.width + ro.x0:y * cfg.width + ro.x1] = b"\x01" * (ro.x1 - ro.x0)
    return out


def roi_stats(roi: Roi, cfg: Cfg, st: dict, gdom: bytearray, kept_map: bytearray | None,
              baseline: Baseline | None) -> dict:
    r, g, b, luma = st["r"], st["g"], st["b"], st["luma"]
    mask = baseline.mask if baseline is not None else None
    n = sr = sg = sb = sl = green = light = peak = masked = 0
    ur = ug = ub = ul = br = bg = bb = bl_ = diff = 0
    for i in roi.indices(cfg):
        n += 1
        sr += r[i]; sg += g[i]; sb += b[i]; sl += luma[i]
        if mask is not None and mask[i]:
            masked += 1
            continue
        ur += r[i]; ug += g[i]; ub += b[i]; ul += luma[i]
        if gdom[i]:
            green += 1
        if kept_map is not None and kept_map[i]:
            light += 1
            if kept_map[i] > peak:
                peak = kept_map[i]
        if baseline is not None:
            r0, g0, b0 = baseline.chan[0][i], baseline.chan[1][i], baseline.chan[2][i]
            br += r0; bg += g0; bb += b0
            l0 = (77 * r0 + 150 * g0 + 29 * b0) >> 8
            bl_ += l0
            diff += abs(luma[i] - l0)
    out = {"name": roi.name, "src": list(roi.src), "box": [roi.x0, roi.y0, roi.x1, roi.y1],
           "px": n, "masked_px": masked, "green_px": green,
           "mean_rgb": [round(sr / n, 1), round(sg / n, 1), round(sb / n, 1)],
           "cast": round((sg - (sr + sb) / 2) / n, 2), "luma": round(sl / n, 2)}
    if baseline is not None:
        # Deltas vs the baseline use only the unmasked pixels of the ROI.
        u = max(1, n - masked)
        out.update(light_px=light, peak=peak,
                   cast_delta=round(((ug - (ur + ub) / 2) - (bg - (br + bb) / 2)) / u, 2),
                   luma_delta=round((ul - bl_) / u, 2),
                   diff=round(diff / u, 2))
    return out


def led_like(bl: Blob, baseline: Baseline, cfg: Cfg) -> bool:
    """LED light, not laser light: a compact blob (not long and thin, not a sparse fan
    or scatter) lying mostly in the LED zone around a learned hot spot and no bigger
    than that hot spot. That is the back-panel LEDs' glow on the cube and the surface
    under it, a second LED that lights when the E-stop box is armed, their glints on
    cables and a hand reaching in. Beams leaving the cube and light on the cabinet or
    floor further out still count."""
    if not baseline.led_spots or bl.area > baseline.led_max:
        return False
    if beam_shaped(bl.area, bl.elongation, cfg) or bl.fill < cfg.led_fill:
        return False
    zone = baseline.zone
    return sum(1 for p in bl.pixels if zone[p]) >= cfg.led_frac * bl.area


def _luma3(c) -> float:
    return (77 * c[0] + 150 * c[1] + 29 * c[2]) / 256


class Watch:
    """--watch regions: coloured light on a surface, against a rolling dark reference
    (see Cfg.watch_chroma). Build one per baseline; call update() after each verdict."""
    OFS = 8  # added to every channel so ratios of near-black channels stay tame

    def __init__(self, regions: list[Roi], cfg: Cfg, baseline: Baseline,
                 ignore: bytearray | None = None):
        self.cfg = cfg
        self.regions = regions
        skip = baseline.mask if ignore is None else map_or(baseline.mask, ignore)
        inside = bytearray(cfg.npx)
        self.idx = []
        for ro in regions:
            ix = [i for i in ro.indices(cfg) if not skip[i] and not inside[i]]
            for i in ix:
                inside[i] = 1
            self.idx.append(ix)
        # The room is every pixel outside the regions and the mask; summed as the
        # frame total minus these excluded pixels.
        self.excl = [i for i in range(cfg.npx) if inside[i] or skip[i]]
        self.room_n = max(1, cfg.npx - len(self.excl))
        self.seed = self.means(*baseline.chan)
        self.hist: deque = deque()
        self.last = None

    def means(self, r, g, b) -> list[tuple[float, float, float]]:
        out = []
        for ix in self.idx:
            n = max(1, len(ix))
            out.append((sum(r[i] for i in ix) / n, sum(g[i] for i in ix) / n,
                        sum(b[i] for i in ix) / n))
        tot = [sum(r) - sum(r[i] for i in self.excl), sum(g) - sum(g[i] for i in self.excl),
               sum(b) - sum(b[i] for i in self.excl)]
        out.append(tuple(v / self.room_n for v in tot))
        return out

    def reference(self) -> list[tuple[float, float, float]]:
        pool = [h[1] for h in self.hist]
        if len(pool) < 3:
            pool.append(self.seed)  # early on, the baseline still has a say
        return [tuple(statistics.median(p[j][c] for p in pool) for c in range(3))
                for j in range(len(self.seed))]

    def measure(self, r, g, b) -> list[dict]:
        cfg, o = self.cfg, self.OFS
        cur = self.means(r, g, b)
        ref = self.reference()
        room, room0 = cur[-1], ref[-1]
        gain = [(room[c] + o) / (room0[c] + o) for c in range(3)]
        yroom = _luma3(room) / max(1.0, _luma3(room0))
        out = []
        for ro, now, was in zip(self.regions, cur, ref):
            pred = [(was[c] + o) * gain[c] for c in range(3)]
            k = min((now[c] + o) / pred[c] for c in range(3))
            extra = [now[c] + o - k * pred[c] for c in range(3)]
            ch = max(range(3), key=lambda c: extra[c])
            rise = _luma3(now) - _luma3(was) * yroom
            out.append({"name": ro.name, "rgb": [round(v, 1) for v in now],
                        "ref": [round(v, 1) for v in was], "chroma": round(extra[ch], 1),
                        "chan": "RGB"[ch], "rise": round(rise, 1),
                        "lit": extra[ch] >= cfg.watch_chroma or rise >= cfg.watch_luma})
        self.last = cur
        return out

    def update(self, t: float, verdict: str) -> None:
        """Feed the verdict of the frame last measured: only DARK frames roll the reference."""
        if verdict == DARK and self.last is not None:
            self.hist.append((t, self.last))
        while self.hist and self.hist[0][0] < t - self.cfg.roll_s:
            self.hist.popleft()
        self.last = None


def analyze(rgb: bytes, cfg: Cfg, baseline: Baseline | None = None,
            rois: list[Roi] | None = None, ignore: bytearray | None = None,
            watch: Watch | None = None) -> dict:
    """Measure one frame. Returns plain numbers (no verdict). With ROIs, light_px,
    max_blob, peak and elongation count only light inside the ROIs (focus);
    light_px_all keeps the whole-frame count, and m['rois'] has per-ROI stats.
    ignore is an optional 0/1 map (see region_map) of pixels whose light never counts.
    watch (with a baseline) adds m['watch'], one entry per watch region."""
    st = frame_stats(rgb, cfg)
    r, g, b = st["r"], st["g"], st["b"]
    gdom = green_dom_map(r, g, b, cfg)
    gabs = gdom if ignore is None else map_andnot(gdom, ignore)
    abs_blobs = [bl for bl in find_blobs(gabs, cfg) if bl.area >= cfg.min_blob]
    m = {
        "luma": round(st["luma_mean"], 2),
        "luma_std": round(st["luma_std"], 2),
        "mean_rgb": [round(v, 1) for v in st["mean_rgb"]],
        "cast": round(st["cast"], 2),
        "green_all": sum(gdom),
        "abs_blob": abs_blobs[0].area if abs_blobs else 0,
        "baseline": baseline is not None,
    }
    m["blank"] = st["luma_mean"] < cfg.blank_luma or st["luma_std"] < cfg.blank_std
    if ignore is not None:
        m["ignore_px"] = sum(ignore)
    if baseline is None:
        m.update(light_px=0, green_up=0, blobs=0, max_blob=0, peak=0, drift_px=0, weak_px=0,
                 led_px=0, led_blobs=0, led_peak=0,
                 elongation=0.0, ncc=None, changed=None, shift=None, shift_fit=None,
                 moved=False, cast_delta=None)
        if rois:
            m["rois"] = [roi_stats(ro, cfg, st, gdom, None, None) for ro in rois]
        return m
    mask = baseline.mask if ignore is None else map_or(baseline.mask, ignore)
    lm, ups = light_map(r, g, b, gdom, baseline.chan, mask, cfg)
    kept, drift, weak, led = [], 0, 0, []
    for bl in find_blobs(lm, cfg, mask, baseline.near):
        if bl.area < cfg.min_blob:
            continue
        if bl.near >= cfg.near_frac * bl.area:
            drift += bl.area
            continue
        if bl.peak < cfg.strong:
            weak += bl.area
            continue
        if led_like(bl, baseline, cfg):
            led.append(bl)
            continue
        kept.append(bl)
    blocks = block_means(st["luma"], cfg)
    ncc, changed = compare_blocks(blocks, baseline.blocks, cfg.block_thr)
    whole = ncc < cfg.moved_ncc and changed > cfg.moved_frac
    dx, dy, fit = estimate_shift(block_means(st["luma"], cfg, SHIFT_CELL, SHIFT_CELL),
                                 baseline.small, cfg)
    shifted = math.hypot(dx, dy) >= cfg.shift_px and fit >= cfg.shift_fit
    m.update(
        light_px=sum(bl.area for bl in kept),
        green_up=ups,
        blobs=len(kept),
        max_blob=kept[0].area if kept else 0,
        peak=max((bl.peak for bl in kept), default=0),
        elongation=round(kept[0].elongation, 2) if kept else 0.0,
        drift_px=drift,
        weak_px=weak,
        led_px=sum(bl.area for bl in led),     # strong light set aside as LED light (evidence)
        led_blobs=len(led),
        led_peak=max((bl.peak for bl in led), default=0),
        ncc=round(ncc, 4),
        changed=round(changed, 4),
        shift=[dx, dy],
        shift_fit=round(fit, 3),
        moved=whole or shifted,
        cast_delta=round(st["cast"] - baseline.cast, 2),
    )
    if watch is not None:
        m["watch"] = watch.measure(r, g, b)
    if rois:
        in_roi = region_map(rois, cfg)
        kept_map = bytearray(cfg.npx)
        focus = []
        for bl in kept:
            inside = [p for p in bl.pixels if in_roi[p]]
            for p in bl.pixels:
                kept_map[p] = lm[p]
            if inside:
                focus.append((len(inside), max(lm[p] for p in inside), bl))
        focus.sort(key=lambda t: -t[0])
        m["light_px_all"] = m["light_px"]
        m.update(light_px=sum(t[0] for t in focus), blobs=len(focus),
                 max_blob=focus[0][0] if focus else 0,
                 peak=max((t[1] for t in focus), default=0),
                 elongation=round(focus[0][2].elongation, 2) if focus else 0.0)
        m["rois"] = [roi_stats(ro, cfg, st, gdom, kept_map, baseline) for ro in rois]
    return m


def judge(m: dict, cfg: Cfg, baseline: Baseline | None) -> tuple[str, str]:
    """Turn measures into (verdict, detail)."""
    if m["blank"]:
        return NOSIG, "blank frame"
    flood_abs = m["cast"] >= cfg.flood_cast
    big_abs = m["abs_blob"] >= cfg.abs_blob_px
    if baseline is None or m["moved"]:
        if flood_abs:
            return LIGHT, "flood"
        if big_abs:
            return LIGHT, "beam"
        if baseline is None:
            return DARK, "no baseline: absolute checks only"
        why = f"ncc {m['ncc']:.2f}, {m['changed']:.0%} of blocks changed"
        dx, dy = m["shift"]
        if dx or dy:
            why += f", view shifted ~{math.hypot(dx, dy):.0f}px"
        return MOVED, why
    if flood_abs or m["cast_delta"] >= cfg.flood_delta:
        return LIGHT, "flood"
    if m["light_px"] >= cfg.light_px + baseline.noise_max:
        if m["max_blob"] >= cfg.beam_px or beam_shaped(m["max_blob"], m["elongation"], cfg):
            return LIGHT, "beam"
        return LIGHT, "dots"
    if any(w["lit"] for w in m.get("watch") or ()):
        return LIGHT, "glow"
    return DARK, ""


# --------------------------------------------------------------------------
# Output helpers
# --------------------------------------------------------------------------

def now_iso() -> str:
    return datetime.now(timezone.utc).astimezone().isoformat(timespec="seconds")


def fmt_line(ts: str, verdict: str, detail: str, m: dict | None, bl: Baseline | None) -> str:
    clock = ts[11:19] if len(ts) >= 19 else ts
    head = f"{clock}  {verdict + (f'({detail})' if verdict == LIGHT and detail else ''):<15}"
    if m is None:
        return f"{head} {detail}"
    parts = [f"light={m['light_px']}" + (f"/pk{m['peak']}" if m['light_px'] else "")] \
        if bl is not None else []
    parts.append(f"green={m['green_all']}")
    if bl is not None:
        parts.append(f"up={m['green_up']}")
        parts.append(f"blob={m['max_blob']}")
        if m.get("led_px"):
            parts.append(f"led={m['led_px']}/pk{m['led_peak']}")
    parts.append(f"abs={m['abs_blob']}")
    cast = f"cast={m['cast']:+.1f}"
    if m.get("cast_delta") is not None:
        cast += f"({m['cast_delta']:+.1f})"
    parts.append(cast)
    if bl is not None:
        parts.append(f"chg={m['changed']:.0%} ncc={m['ncc']:.2f} mask={bl.mask_px}")
    parts.append(f"Y={m['luma']:.0f}")
    if m.get("watch"):
        parts.append("watch=" + ",".join(
            f"{w['name']}:{w['chan']}{w['chroma']:+.0f}/Y{w['rise']:+.0f}" for w in m["watch"]))
    if m.get("rois"):
        parts.append("roi=" + ",".join(
            f"{ro['name']}:{ro['light_px']}/{ro['green_px']}" if "light_px" in ro
            else f"{ro['name']}:g{ro['green_px']}" for ro in m["rois"]))
    tail = f"  [{detail}]" if detail and verdict != LIGHT else ""
    return f"{head} {' '.join(parts)}{tail}"


class Recorder:
    """JSON-lines log plus saved frames, all under one output directory."""

    def __init__(self, out_dir: str, log_path: str | None, save: bool = True):
        self.out_dir = out_dir
        self.frames_dir = os.path.join(out_dir, "frames")
        self.log_path = log_path or os.path.join(out_dir, "camwatch.jsonl")
        self.save_frames = save
        os.makedirs(out_dir, exist_ok=True)

    def log(self, rec: dict) -> None:
        with open(self.log_path, "a") as f:
            f.write(json.dumps(rec, separators=(",", ":")) + "\n")

    def save(self, jpeg: bytes | None, verdict: str, ts_epoch: float) -> str | None:
        if not (self.save_frames and jpeg):
            return None
        os.makedirs(self.frames_dir, exist_ok=True)
        stamp = time.strftime("%Y%m%d-%H%M%S", time.localtime(ts_epoch))
        name = f"{stamp}_{verdict.replace(' ', '_').lower()}.jpg"
        path = os.path.join(self.frames_dir, name)
        with open(path, "wb") as f:
            f.write(jpeg)
        return path


def record(m: dict | None, verdict: str, detail: str, ts: str, source: str, saved: str | None,
           bl: Baseline | None) -> dict:
    rec = {"ts": ts, "verdict": verdict, "detail": detail, "source": source,
           "exit": EXIT_CODES[verdict]}
    if m is not None:
        rec.update({k: v for k, v in m.items()})
    if bl is not None:
        rec["mask_px"] = bl.mask_px
        rec["noise_max"] = bl.noise_max
    if saved:
        rec["saved"] = saved
    return rec


# --------------------------------------------------------------------------
# Modes
# --------------------------------------------------------------------------

def grab(args, cfg: Cfg) -> tuple[bytes, bytes]:
    jpeg = fetch_jpeg(args.url, timeout=args.timeout)
    return jpeg, decode_jpeg(jpeg, cfg)


def load_baseline(args, cfg: Cfg) -> Baseline | None:
    if args.no_baseline or not os.path.exists(args.baseline):
        return None
    try:
        return Baseline.load(args.baseline, cfg)
    except (OSError, ValueError, KeyError) as e:
        print(f"warning: ignoring baseline {args.baseline}: {e}", file=sys.stderr)
        return None


def describe_baseline(bl: Baseline, where: str) -> str:
    s = (f"baseline {where}: {bl.frames} frames, mask {bl.mask_px} px "
         f"({bl.mask_px / bl.cfg.npx:.2%}), noise<= {bl.noise_max} px, "
         f"cast {bl.cast:+.1f}, stability {bl.stability:.2f}")
    if bl.zone_px:
        big = max(bl.led_spots, key=lambda sp: sp["px"])
        s += (f", LED zone {bl.zone_px} px ({bl.zone_px / bl.cfg.npx:.1%}; "
              f"largest hot spot {big['px']} px, reach {big['reach']} px)")
    for w in bl.warnings:
        s += f"\n  warning: {w}"
    return s


def make_watch(args, cfg: Cfg, bl: Baseline | None) -> Watch | None:
    regions = getattr(args, "watch_regions", None)
    if not regions or bl is None:
        return None
    return Watch(regions, cfg, bl, getattr(args, "ignore_map", None))


def describe_watch(w: Watch) -> str:
    return "watching " + ", ".join(
        f"{ro.name} ({len(ix)} px, dark ref RGB {'/'.join(f'{v:.0f}' for v in ref)})"
        for ro, ix, ref in zip(w.regions, w.idx, w.seed)) + \
        f"; LIGHT(glow) at chroma >= {w.cfg.watch_chroma:g} or luma >= {w.cfg.watch_luma:g}, " \
        f"reference rolls over {w.cfg.roll_s:g} s of DARK samples"


def run_once(args, cfg: Cfg) -> int:
    rec = Recorder(args.out, args.log, save=not args.no_save)
    bl = load_baseline(args, cfg)
    ts = now_iso()
    last_err = ""
    for attempt in range(max(1, args.retries)):
        try:
            jpeg, rgb = grab(args, cfg)
            break
        except FrameError as e:
            last_err = str(e)
            time.sleep(0.5)
    else:
        line = fmt_line(ts, NOSIG, last_err, None, bl)
        print(line, flush=True)
        r = record(None, NOSIG, last_err, ts, args.url, None, bl)
        rec.log(r)
        if args.json:
            print(json.dumps(r))
        return EXIT_CODES[NOSIG]
    m = analyze(rgb, cfg, bl, args.rois, args.ignore_map, make_watch(args, cfg, bl))
    verdict, detail = judge(m, cfg, bl)
    saved = rec.save(jpeg, verdict, time.time()) if verdict in (LIGHT, MOVED) else None
    print(fmt_line(ts, verdict, detail, m, bl), flush=True)
    r = record(m, verdict, detail, ts, args.url, saved, bl)
    rec.log(r)
    if args.json:
        print(json.dumps(r))
    return EXIT_CODES[verdict]


def learn_frames(args, cfg: Cfg, count: int, interval: float, label: str = "LEARN") -> list[bytes]:
    frames = []
    misses = 0
    while len(frames) < count:
        t0 = time.monotonic()
        ts = now_iso()
        try:
            _, rgb = grab(args, cfg)
        except FrameError as e:
            misses += 1
            print(fmt_line(ts, NOSIG, str(e), None, None), flush=True)
            if misses > 3 * count:
                raise
        else:
            frames.append(rgb)
            m = analyze(rgb, cfg, None)
            v, d = judge(m, cfg, None)
            note = "" if v == DARK else f"  <- looks {v}({d}); baseline may hide it"
            print(f"{ts[11:19]}  {label} {len(frames)}/{count}  green={m['green_all']} "
                  f"abs={m['abs_blob']} cast={m['cast']:+.1f} Y={m['luma']:.0f}{note}", flush=True)
        if len(frames) < count:
            time.sleep(max(0.0, interval - (time.monotonic() - t0)))
    return frames


def run_learn(args, cfg: Cfg) -> int:
    try:
        frames = learn_frames(args, cfg, args.learn_frames, args.learn_interval)
    except FrameError as e:
        print(f"learn failed: {e}", file=sys.stderr)
        return 2
    bl = Baseline.build(frames, cfg, source=args.url)
    bl.save(args.baseline)
    print(describe_baseline(bl, f"saved to {args.baseline}"), flush=True)
    return 0


def run_watch(args, cfg: Cfg) -> int:
    rec = Recorder(args.out, args.log, save=not args.no_save)
    bl = None if args.relearn else load_baseline(args, cfg)
    if bl is not None:
        print(describe_baseline(bl, f"loaded from {args.baseline}"), flush=True)
    else:
        print(f"learning a dark baseline from {args.learn_frames} frames "
              f"(keep the laser off) ...", flush=True)
        try:
            frames = learn_frames(args, cfg, args.learn_frames, args.learn_interval)
        except FrameError as e:
            print(f"learn failed: {e}", file=sys.stderr)
            return 2
        bl = Baseline.build(frames, cfg, source=args.url)
        if not args.no_baseline:
            bl.save(args.baseline)
        print(describe_baseline(bl, f"learned (saved to {args.baseline})"), flush=True)
        rec.log({"ts": now_iso(), "event": "baseline", "mask_px": bl.mask_px,
                 "noise_max": bl.noise_max, "cast": round(bl.cast, 2), "warnings": bl.warnings})

    watch = make_watch(args, cfg, bl)
    if watch is not None:
        print(describe_watch(watch), flush=True)
    glow_since = None
    glow_hinted = False
    prev = None
    moved_run = 0
    hinted = False
    recent: deque = deque(maxlen=args.learn_frames)
    deadline = time.monotonic() + args.duration if args.duration else None
    n = 0
    while True:
        t0 = time.monotonic()
        ts, te = now_iso(), time.time()
        jpeg = rgb = None
        try:
            jpeg, rgb = grab(args, cfg)
        except FrameError as e:
            m, verdict, detail = None, NOSIG, str(e)
        else:
            m = analyze(rgb, cfg, bl, args.rois, args.ignore_map, watch)
            verdict, detail = judge(m, cfg, bl)
        if watch is not None:
            watch.update(te, verdict)
        saved = None
        if verdict != prev and verdict in (LIGHT, MOVED):
            saved = rec.save(jpeg, verdict, te)
        line = fmt_line(ts, verdict, detail, m, bl)
        if verdict != prev and prev is not None:
            line += f"   <- was {prev}"
        if saved:
            line += f"   saved {os.path.relpath(saved)}"
        print(line, flush=True)
        rec.log(record(m, verdict, detail, ts, args.url, saved, bl))
        prev = verdict

        # Only DARK frames roll the watch reference, so a step change in the room's own
        # light (a lamp on the tower) would keep reading LIGHT(glow): say so once.
        if verdict == LIGHT and detail == "glow":
            glow_since = te if glow_since is None else glow_since
            if te - glow_since >= cfg.watch_hint_s and not glow_hinted:
                print(f"{now_iso()[11:19]}  HINT  a watch region has read lit for "
                      f"{te - glow_since:.0f} s: if the laser is OFF, restart with --relearn", flush=True)
                glow_hinted = True
        else:
            glow_since, glow_hinted = None, False

        # After the camera has been moved and has settled again: hint, or (opt-in) re-learn.
        # Re-learning masks anything steady in the new view, a lit static beam included,
        # so it is off by default.
        if verdict == MOVED and rgb is not None:
            moved_run += 1
            recent.append(rgb)
        else:
            moved_run = 0
            recent.clear()
            hinted = False
        settled = len(recent) == recent.maxlen and min(
            compare_blocks(block_means(luma_of(*channels(a)), cfg),
                           block_means(luma_of(*channels(b_)), cfg), cfg.block_thr)[0]
            for a, b_ in zip(list(recent)[:-1], list(recent)[1:])) >= 0.9 \
            if len(recent) >= 2 else False
        if settled and not args.relearn_after and not hinted:
            print(f"{now_iso()[11:19]}  HINT  camera looks settled in a new view: with the laser "
                  f"OFF, restart with --relearn (or run --learn) to judge this view", flush=True)
            hinted = True
        if args.relearn_after and settled and moved_run >= max(args.relearn_after, args.learn_frames):
            cand = Baseline.build(list(recent), cfg, source=args.url)
            if cand.stability >= 0.9 and not cand.warnings:
                bl = cand
                if not args.no_baseline:
                    bl.save(args.baseline)
                watch = make_watch(args, cfg, bl)
                msg = describe_baseline(bl, "re-learned after camera move")
                print(f"{now_iso()[11:19]}  REBASELINE  {msg}", flush=True)
                rec.log({"ts": now_iso(), "event": "rebaseline", "mask_px": bl.mask_px,
                         "noise_max": bl.noise_max, "cast": round(bl.cast, 2)})
                moved_run = 0
                recent.clear()
                prev = None

        n += 1
        if args.count and n >= args.count:
            break
        if deadline and time.monotonic() >= deadline:
            break
        time.sleep(max(0.0, args.interval - (time.monotonic() - t0)))
    return EXIT_CODES[prev] if prev else 0


def run_files(args, cfg: Cfg) -> int:
    """Offline: judge local JPEG files, optionally against a baseline learned from other files."""
    bl = None
    if args.baseline_from:
        frames = [decode_jpeg(open(p, "rb").read(), cfg) for p in args.baseline_from]
        bl = Baseline.build(frames, cfg, source="files")
        print(describe_baseline(bl, f"from {len(frames)} file(s)"))
    elif not args.no_baseline:
        bl = load_baseline(args, cfg)
    watch = make_watch(args, cfg, bl)
    if watch is not None:
        print(describe_watch(watch))
    code = 0
    # Files are taken as samples --interval seconds apart, in the order given, so the
    # watch reference rolls as it would in the watcher.
    for k, p in enumerate(args.files):
        try:
            rgb = decode_jpeg(open(p, "rb").read(), cfg)
        except (OSError, FrameError) as e:
            print(f"{os.path.basename(p)}: {NOSIG} ({e})")
            code = 2
            continue
        m = analyze(rgb, cfg, bl, args.rois, args.ignore_map, watch)
        verdict, detail = judge(m, cfg, bl)
        if watch is not None:
            watch.update(k * args.interval, verdict)
        print(f"{os.path.basename(p)}: " + fmt_line("", verdict, detail, m, bl).strip())
        if args.json:
            print(json.dumps(record(m, verdict, detail, "", p, None, bl)))
        code = EXIT_CODES[verdict]
    return code


# --------------------------------------------------------------------------
# Self-test (synthetic frames, no network) and fixtures
# --------------------------------------------------------------------------

class _Lcg:
    def __init__(self, seed: int):
        self.s = seed & 0xFFFFFFFF

    def next(self) -> int:
        self.s = (1103515245 * self.s + 12345) & 0x7FFFFFFF
        return self.s


def _clip(v: float) -> int:
    return 0 if v < 0 else 255 if v > 255 else int(v)


LED_POS = (150, 118)


def synth_room(cfg: Cfg, seed: int, dx: int = 0, dy: int = 0, gain: float = 1.0,
               led: bool = True, led_boost: int = 0) -> bytearray:
    """A dim room seen from behind the cube: wall, wicker cabinet, wood floor, a table, the LED."""
    w, h = cfg.width, cfg.height
    rnd = _Lcg(seed)
    out = bytearray(w * h * 3)
    for y in range(h):
        sy = y + dy
        for x in range(w):
            sx = x + dx
            if sy > 110:                                   # wood floor with plank stripes
                plank = (sx // 23 + sy // 40) % 3
                c = (120 - 12 * plank, 78 - 8 * plank, 48 - 5 * plank)
            elif 30 <= sx <= 110 and 35 <= sy <= 110:     # wicker cabinet, woven texture
                t = ((sx // 4) + (sy // 4)) % 2
                c = (150 + 25 * t, 120 + 20 * t, 70 + 10 * t)
            elif 200 <= sx <= 290 and 60 <= sy <= 105:    # dark table
                c = (45, 35, 30)
            elif 180 <= sx <= 300 and 10 <= sy <= 40:     # window, brighter
                c = (170, 175, 185)
            else:                                          # warm grey wall with a gradient
                c = (90 + sy // 6, 85 + sy // 6, 80 + sy // 7)
            n = (rnd.next() >> 8) % 9 - 4
            i = (y * w + x) * 3
            out[i] = _clip((c[0] + n) * gain)
            out[i + 1] = _clip((c[1] + n) * gain)
            out[i + 2] = _clip((c[2] + n) * gain)
    if led:
        draw_led(out, cfg, LED_POS[0] - dx, LED_POS[1] - dy, led_boost)
    return out


def draw_led(img: bytearray, cfg: Cfg, lx: int, ly: int, boost: float = 0) -> None:
    """A green LED: white-hot core, green glow around it."""
    w, h = cfg.width, cfg.height
    for yy in range(ly - 5, ly + 6):
        for xx in range(lx - 5, lx + 6):
            if not (0 <= xx < w and 0 <= yy < h):
                continue
            d = math.hypot(xx - lx, yy - ly)
            i = (yy * w + xx) * 3
            if d <= 1.2:
                img[i:i + 3] = bytes((245, 255, 245))
            elif d <= 3.2 + boost:
                img[i:i + 3] = bytes((40, 210, 70))
            elif d <= 4.6 + boost:
                img[i:i + 3] = bytes((60, 150, 70))


def add_green(img: bytearray, cfg: Cfg, x: int, y: int, amount: int = 140) -> None:
    if 0 <= x < cfg.width and 0 <= y < cfg.height:
        i = (y * cfg.width + x) * 3
        img[i] = _clip(img[i] + amount // 10)
        img[i + 1] = _clip(img[i + 1] + amount)
        img[i + 2] = _clip(img[i + 2] + amount // 6)


def draw_fan(img: bytearray, cfg: Cfg, ox: int, oy: int, rays: int = 7, length: int = 110,
             spread: float = 70.0, heading: float = 20.0, amount: int = 120, start: int = 6) -> None:
    for k in range(rays):
        a = math.radians(heading - spread / 2 + spread * k / max(1, rays - 1))
        for t in range(start, length):
            x, y = int(round(ox + t * math.cos(a))), int(round(oy + t * math.sin(a)))
            add_green(img, cfg, x, y, amount)


def draw_dots(img: bytearray, cfg: Cfg, pts, amount: int = 170) -> None:
    for (x, y) in pts:
        for yy in range(y - 1, y + 2):
            for xx in range(x - 1, x + 2):
                add_green(img, cfg, xx, yy, amount)


def shift_image(img: bytes, cfg: Cfg, dx: int, dy: int) -> bytearray:
    """The view moved: output(x, y) = input(x + dx, y + dy), edges repeated."""
    w, h = cfg.width, cfg.height
    out = bytearray(len(img))
    for y in range(h):
        sy = min(h - 1, max(0, y + dy))
        for x in range(w):
            sx = min(w - 1, max(0, x + dx))
            o, i = 3 * (y * w + x), 3 * (sy * w + sx)
            out[o:o + 3] = img[i:i + 3]
    return out


def paint_person(img: bytes, cfg: Cfg, frac: float, color=(200, 150, 130)) -> bytearray:
    """Someone sitting at the left edge, covering frac of the width (bright clothes/skin)."""
    out = bytearray(img)
    w = cfg.width
    for y in range(cfg.height // 8, cfg.height):
        for x in range(int(w * frac)):
            out[3 * (y * w + x):3 * (y * w + x) + 3] = bytes(color)
    return out


def flood(img: bytearray) -> bytearray:
    out = bytearray(len(img))
    for i in range(0, len(img), 3):
        out[i] = _clip(img[i] * 0.45)
        out[i + 1] = _clip(img[i + 1] * 0.6 + 120)
        out[i + 2] = _clip(img[i + 2] * 0.5 + 10)
    return out


def tint(img: bytes, idx, add=(0, 0, 0), mul: float = 1.0) -> bytearray:
    """Scale then add a colour to the given pixel indices (all pixels when idx is None)."""
    out = bytearray(img)
    for i in (range(len(img) // 3) if idx is None else idx):
        for c in range(3):
            out[3 * i + c] = _clip(img[3 * i + c] * mul + add[c])
    return out


def _check(results: list, name: str, ok: bool, info: str) -> None:
    results.append((name, ok, info))
    print(f"  {'PASS' if ok else 'FAIL'}  {name:<34} {info}", flush=True)


def selftest_synthetic(cfg: Cfg) -> list:
    print("synthetic frames (320x180, no network):")
    res: list = []
    base_frames = [bytes(synth_room(cfg, seed=11 + k)) for k in range(5)]
    bl = Baseline.build(base_frames, cfg, source="synthetic")
    lx, ly = LED_POS
    led_px = [ly * cfg.width + lx + d for d in (-3, -2, 2, 3)] + [(ly + 3) * cfg.width + lx]
    covered = all(bl.mask[i] for i in led_px)
    _check(res, "LED hot spot learned into mask", covered and 0 < bl.mask_px < 400,
           f"mask={bl.mask_px}px noise<={bl.noise_max} warnings={len(bl.warnings)}")

    def verdict_of(img, base=bl):
        m = analyze(bytes(img), cfg, base)
        v, d = judge(m, cfg, base)
        return v, d, m

    def info(v, d, m):
        extra = f"({d})" if d else ""
        return (f"-> {v}{extra} light={m['light_px']} up={m['green_up']} abs={m['abs_blob']} "
                f"cast={m['cast']:+.1f} ncc={m['ncc'] if m['ncc'] is not None else '-'}")

    v, d, m = verdict_of(synth_room(cfg, seed=99, led_boost=1))
    _check(res, "dark frame, LED glare masked", v == DARK, info(v, d, m))

    v, d, m = verdict_of(synth_room(cfg, seed=98, gain=1.25))
    _check(res, "exposure change stays DARK", v == DARK, info(v, d, m))

    img = synth_room(cfg, seed=97)
    for y in range(40, 130):            # a person walks through part of the view
        for x in range(225, 270):
            i = (y * cfg.width + x) * 3
            img[i:i + 3] = bytes((185, 120, 120))
    v, d, m = verdict_of(img)
    _check(res, "person in view stays DARK", v == DARK, info(v, d, m))

    v, d, m = verdict_of(paint_person(synth_room(cfg, seed=91), cfg, 0.35))
    _check(res, "person at left edge stays DARK", v == DARK, info(v, d, m))

    v, d, m = verdict_of(synth_room(cfg, seed=90, dx=3, dy=1))
    _check(res, "3px camera jitter stays DARK", v == DARK, info(v, d, m))

    v, d, m = verdict_of(synth_room(cfg, seed=89, dx=12, dy=6))
    _check(res, "12px camera bump -> CAMERA MOVED", v == MOVED, info(v, d, m))

    img = synth_room(cfg, seed=96)
    draw_fan(img, cfg, 160, 60)
    v, d, m = verdict_of(img)
    _check(res, "beam fan detected", v == LIGHT and d == "beam", info(v, d, m))

    rois = parse_rois(["fan=0.5,0.15,0.5,0.6", "left=0,0,600,1080"], "1920x1080", cfg)
    ok_parse = (rois[0].x0, rois[0].y0, rois[0].x1, rois[0].y1) == (160, 27, 320, 135) \
        and (rois[1].x0, rois[1].x1, rois[1].y1) == (0, 100, 180)
    m_in = analyze(bytes(img), cfg, bl, rois[:1])
    m_out = analyze(bytes(img), cfg, bl, rois[1:])
    v_in, v_out = judge(m_in, cfg, bl)[0], judge(m_out, cfg, bl)[0]
    per = {ro["name"]: ro["light_px"] for ro in analyze(bytes(img), cfg, bl, rois)["rois"]}
    _check(res, "--roi focus and per-ROI stats",
           ok_parse and v_in == LIGHT and v_out == DARK and per["fan"] > 100 and per["left"] == 0,
           f"fan roi -> {v_in} ({m_in['light_px']}px), left roi -> {v_out}, per-ROI light {per}")

    # Boxes follow the frame, not the camera's pixel count: the same region given in
    # 1280x720 pixels, 1920x1080 pixels or fractions lands on the same analysis pixels.
    boxes = [parse_rois([spec], size, cfg)[0] for spec, size in
             (("c=720,120,240,240", "1280x720"), ("c=1080,180,360,360", "1920x1080"),
              ("c=0.5625,0.1667,0.1875,0.3333", "1920x1080"))]
    corners = {(b.x0, b.y0, b.x1, b.y1) for b in boxes}
    _check(res, "--roi/--ignore boxes scale with frame", len(corners) == 1,
           f"1280x720, 1920x1080 and fraction boxes -> {sorted(corners)}")

    img = synth_room(cfg, seed=95)
    draw_dots(img, cfg, [(60, 150), (250, 140), (200, 165)])
    v, d, m = verdict_of(img)
    _check(res, "dots on floor detected", v == LIGHT, info(v, d, m))

    # A second LED lights up beside the learned one (the E-stop "armed" LED on the
    # cube's back panel): LED light, not laser light. With the LED zone off it is
    # the old false "beam".
    img = synth_room(cfg, seed=88)
    draw_led(img, cfg, lx, ly + 13)
    v, d, m = verdict_of(img)
    cfg0 = replace(cfg, led_reach=0.0)
    bl0 = Baseline.build(base_frames, cfg0, source="synthetic")
    m0 = analyze(bytes(img), cfg0, bl0)
    v0 = judge(m0, cfg0, bl0)[0]
    _check(res, "second LED by the cube stays DARK", v == DARK and m["led_px"] > 0 and v0 == LIGHT,
           info(v, d, m) + f" led={m['led_px']} (zone off: {v0})")

    img = synth_room(cfg, seed=87)
    draw_fan(img, cfg, lx, ly, rays=7, length=100, spread=60, heading=-90, start=8)
    v, d, m = verdict_of(img)
    _check(res, "beam fan leaving the LED detected", v == LIGHT and d == "beam", info(v, d, m))

    img = synth_room(cfg, seed=86)
    draw_dots(img, cfg, [(lx, ly - 25), (lx + 30, ly)])
    v, d, m = verdict_of(img)
    _check(res, "dots just outside LED zone detected", v == LIGHT, info(v, d, m))

    v, d, m = verdict_of(flood(synth_room(cfg, seed=94)))
    _check(res, "green flood detected", v == LIGHT and d == "flood", info(v, d, m))

    v, d, m = verdict_of(synth_room(cfg, seed=93, dx=70, dy=28))
    _check(res, "camera move detected (LED off-mask)", v == MOVED, info(v, d, m))

    img = synth_room(cfg, seed=92, dx=70, dy=28)
    draw_fan(img, cfg, 160, 60, rays=11, length=150, spread=90)
    v, d, m = verdict_of(flood(img))
    _check(res, "moved + flood still LIGHT", v == LIGHT, info(v, d, m))

    v, d, m = verdict_of(bytearray(cfg.npx * 3))
    _check(res, "black frame -> NO SIGNAL", v == NOSIG, info(v, d, m))

    bl2 = Baseline.from_json(json.loads(json.dumps(bl.to_json())), cfg)
    v1 = analyze(bytes(synth_room(cfg, seed=99)), cfg, bl)
    v2 = analyze(bytes(synth_room(cfg, seed=99)), cfg, bl2)
    _check(res, "baseline save/load round trip", bl2.mask == bl.mask and v1 == v2,
           f"mask={bl2.mask_px}px")

    # --watch on the wall behind the cabinet: coloured light there reads LIGHT(glow);
    # a camera exposure change over the whole frame does not.
    wall = parse_rois(["wall=0.05,0.05,0.25,0.3"], "1920x1080", cfg)
    room = bytes(synth_room(cfg, seed=91))
    wv = []
    for label, img in (("magenta on wall", tint(room, Watch(wall, cfg, bl).idx[0], (35, 0, 60))),
                       ("exposure x1.25", tint(room, None, mul=1.25)), ("plain", room)):
        mw = analyze(bytes(img), cfg, bl, watch=Watch(wall, cfg, bl))
        wv.append((label, *judge(mw, cfg, bl), mw["watch"][0]))
    _check(res, "--watch: colour on wall, not exposure",
           [v[1:3] for v in wv] == [(LIGHT, "glow"), (DARK, ""), (DARK, "")],
           "; ".join(f"{lab} -> {v}{f'({d})' if d else ''} {w['chan']}{w['chroma']:+.0f}/Y{w['rise']:+.0f}"
                     for lab, v, d, w in wv))

    jpeg = b"\xff\xd8" + bytes(range(256)) * 3 + b"\xff\xd9"
    body = (b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: %d\r\n\r\n" % len(jpeg)
            + jpeg + b"\r\n--frame\r\nContent-Type: image/jpeg\r\n\r\n" + jpeg + b"\r\n")
    fp = io.BytesIO(body)
    a, b2 = read_mjpeg_frame(fp), read_mjpeg_frame(fp)
    _check(res, "MJPEG parser (with/without length)", a == jpeg and b2 == jpeg,
           f"{len(a)}+{len(b2)} bytes")
    return res


# Real webcam frames, downscaled to 320x180 (see fixtures/README.md for where each came from).
FIXTURE_BASELINE = ["dark_led_a.jpg", "dark_led_b.jpg", "dark_led_c.jpg", "dark_led_d.jpg"]
FIXTURE_CASES = [
    # (file, expected verdict, expected detail or None)
    ("dark_led_e.jpg", DARK, None),            # same view, later, person moving in the mirror
    ("dark_led_f.jpg", DARK, None),            # a frame the old pixel-count watcher called "lit"
    ("lit_flood_closeup.jpg", LIGHT, "flood"),  # beam straight into the lens
    ("lit_fan_sideways.jpg", MOVED, None),     # other view: cannot be judged against this baseline
    ("lit_fan_moving.jpg", MOVED, None),       # camera being carried, beam streak in view
    ("lit_flood_1254.jpg", LIGHT, "flood"),    # 12:54:06 UTC, LaserOS flood into the lens
    # LED light the running watcher called LIGHT with no laser lit (T17). UTC times.
    ("dark_hand_glint.jpg", DARK, None),       # 13:41:45 hand by the LEDs, green on a finger (was dots)
    ("dark_glint_cable.jpg", DARK, None),      # 13:42:35 LED glint on a cable (was dots, 13:42-13:49)
    ("dark_hand_ledglow.jpg", DARK, None),     # 14:08:59 arm over the cube moving the E-stop (was beam)
    ("dark_ledglow_estop_moved.jpg", DARK, None),  # 14:09:14 E-stop moved: LED glow on the ottoman (was beam)
    ("dark_ledglow_armed.jpg", DARK, None),    # 14:12:25 after blackout, both back-panel LEDs lit (was beam)
    # The camera came back at 1280x720 in a new view at 14:34:17 UTC (the view the
    # stale baseline above still covers). Full-size frame: decoding scales it to 320x180.
    ("dark_720p_leds_143417.jpg", DARK, None),  # 14:34:17 laser off, green+white status LEDs (was beam)
    ("lit_720p_tower_green_144830.jpg", LIGHT, None),  # 14:48:30 brightness sweep, green on tower+cabinet
]
# The fixtures above that read LIGHT before the LED zone existed.
LED_FIXTURES = ["dark_hand_glint.jpg", "dark_glint_cable.jpg", "dark_hand_ledglow.jpg",
                "dark_ledglow_estop_moved.jpg", "dark_ledglow_armed.jpg", "dark_720p_leds_143417.jpg"]
# Frames camwatch still gets wrong against the fixture baseline. Reported by --selftest,
# not counted as failures, so each gap stays visible until it is closed.
KNOWN_GAPS = [
    # (file, true verdict, why it is wrong)
    ("dark_720p_green_corner_150022.jpg", DARK,
     "green object new at the top-right edge (15:00:22 UTC, laser off), unknown to the "
     "stale baseline; DARK against a baseline of this view (below), or --ignore it"),
]
# The 1280x720 view with a baseline of its own (recording frames 14:47:42-14:48:02, laser
# off) and --watch on the tower the beam lands on. Each frame is judged against the
# learned reference alone (the rolling reference is tested separately).
WATCH_BASELINE = ["dark_720p_base_a.jpg", "dark_720p_base_b.jpg", "dark_720p_base_c.jpg"]
WATCH_BOX = ("tower=500,0,200,300", "1280x720")
WATCH_CASES = [
    ("dark_720p_leds_143417.jpg", DARK, None),         # status LEDs (watcher JPEG, 14 min earlier)
    ("dark_720p_haze_150002.jpg", DARK, None),         # exposure settling, everything washed out
    ("dark_720p_warm_150026.jpg", DARK, None),         # room warms, a person walks in at the right
    ("dark_720p_green_corner_150022.jpg", DARK, None),  # the green object is part of this view
    ("lit_720p_tower_green_144830.jpg", LIGHT, None),  # brightness sweep, 100% green
    ("lit_720p_green10_144858.jpg", LIGHT, None),      # brightness sweep, 10% green
    ("lit_720p_colour_balance_144912.jpg", LIGHT, "glow"),  # colour balance: pink-white
    ("lit_720p_magenta_tower_145144.jpg", LIGHT, "glow"),   # E probes: magenta
]


def selftest_fixtures(cfg: Cfg) -> list:
    fdir = os.path.join(SCRIPT_DIR, "fixtures")
    res: list = []
    if not shutil.which("ffmpeg"):
        print("fixtures: SKIP (ffmpeg not on PATH)")
        return res
    if not os.path.isdir(fdir):
        print("fixtures: SKIP (no fixtures directory)")
        return res
    print(f"real webcam fixtures ({fdir}):")
    names = (FIXTURE_BASELINE + [c[0] for c in FIXTURE_CASES] + [g[0] for g in KNOWN_GAPS]
             + WATCH_BASELINE + [c[0] for c in WATCH_CASES])
    dec = {}
    for name in names:
        p = os.path.join(fdir, name)
        if os.path.exists(p):
            with open(p, "rb") as f:
                dec[name] = decode_jpeg(f.read(), cfg)
    base = [dec[n] for n in FIXTURE_BASELINE if n in dec]
    if len(base) < 2:
        print("  SKIP  baseline fixtures missing")
        return res
    bl = Baseline.build(base, cfg, source="fixtures")
    _check(res, "baseline from real dark frames", not bl.warnings and bl.mask_px > 0,
           f"mask={bl.mask_px}px ({bl.mask_px / cfg.npx:.1%}) noise<={bl.noise_max} "
           f"stability={bl.stability:.2f} LED zone={bl.zone_px}px "
           f"reach={max((sp['reach'] for sp in bl.led_spots), default=0)}px")

    def run(name, rgb, base, c=cfg, ignore=None):
        m = analyze(bytes(rgb), c, base, ignore=ignore)
        v, d = judge(m, c, base)
        light = f"light={m['light_px']}/pk{m['peak']} up={m['green_up']} " if base is not None else ""
        led = f"led={m['led_px']}/pk{m['led_peak']} " if m["led_px"] else ""
        ncc = f" ncc={m['ncc']:.2f}" if m["ncc"] is not None else ""
        return v, d, (f"-> {v}{f'({d})' if d else ''} {light}{led}abs={m['abs_blob']} "
                      f"cast={m['cast']:+.1f}{ncc}")

    for name, want, want_detail in FIXTURE_CASES:
        if name not in dec:
            continue
        v, d, info = run(name, dec[name], bl)
        _check(res, name, v == want and (want_detail is None or d == want_detail), info)
    for name, want, why in KNOWN_GAPS:
        if name in dec:
            v, d, info = run(name, dec[name], bl)
            print(f"  {'GAP ' if v != want else 'OK  '}  {name:<34} {info} (truth: {want}; {why})",
                  flush=True)

    # The same LED frames with the LED zone turned off: the old false LIGHT, so these
    # fixtures keep exercising the bug they were added for.
    led_names = [n for n in LED_FIXTURES if n in dec]
    if led_names:
        cfg0 = replace(cfg, led_reach=0.0)
        bl0 = Baseline.build(base, cfg0, source="fixtures")
        old = {n: run(n, dec[n], bl0, cfg0)[:2] for n in led_names}
        _check(res, "LED frames with the zone off", all(v == LIGHT for v, _ in old.values()),
               "-> " + ", ".join(f"{v}({d})" for v, d in old.values()) + " (the T17 false positives)")

    if "dark_ledglow_armed.jpg" in dec:
        # Laser light painted onto a real LED-glow frame: a fan leaving the cube and
        # dots on the cabinet and floor must still count next to the ignored LED glow.
        for label, amount in (("", 110), (" faint", 55)):
            img = bytearray(dec["dark_ledglow_armed.jpg"])
            draw_fan(img, cfg, 160, 92, rays=6, length=75, spread=50, heading=-80,
                     amount=amount, start=12)
            v, d, info = run("fan", img, bl)
            _check(res, f"painted fan{label} by LED glow", v == LIGHT and d == "beam", info)
            img = bytearray(dec["dark_ledglow_armed.jpg"])
            draw_dots(img, cfg, [(185, 40), (232, 92), (205, 70)], amount=amount + 30)
            v, d, info = run("dots", img, bl)
            _check(res, f"painted dots{label} by LED glow", v == LIGHT and d == "dots", info)

    if "dark_led_e.jpg" in dec:
        # Laser light painted onto a real dark frame, where the beam would land
        # (wicker cabinet, wood floor), at full and at faint intensity.
        for label, amount in (("", 110), (" faint", 55)):
            img = bytearray(dec["dark_led_e.jpg"])
            draw_fan(img, cfg, 160, 92, rays=6, length=75, spread=50, heading=-80,
                     amount=amount, start=12)
            v, d, info = run("fan", img, bl)
            _check(res, f"painted fan{label} on real frame", v == LIGHT, info)
            img = bytearray(dec["dark_led_e.jpg"])
            draw_dots(img, cfg, [(185, 40), (232, 92), (205, 70)], amount=amount + 30)
            v, d, info = run("dots", img, bl)
            _check(res, f"painted dots{label} on real frame", v == LIGHT and d == "dots", info)

    if "dark_led_e.jpg" in dec:
        e = dec["dark_led_e.jpg"]
        v, d, info = run("person", paint_person(e, cfg, 0.35), bl)
        _check(res, "person (35% of width) on real frame", v == DARK, info)
        v, d, info = run("jitter", shift_image(e, cfg, 2, 1), bl)
        _check(res, "2px jitter of real frame", v == DARK, info)
        v, d, info = run("bump", shift_image(e, cfg, 16, 8), bl)
        _check(res, "16px bump of real frame", v == MOVED, info)

        # --ignore: light inside an ignored box never counts; elsewhere it still does.
        img = bytearray(e)
        draw_dots(img, cfg, [(185, 40), (232, 92), (205, 70)], amount=140)
        cab = parse_rois(["cabinet=1080,200,360,380"], "1920x1080", cfg)
        far = parse_rois(["left=0,0,0.25,1"], "1920x1080", cfg)
        v1, _, info1 = run("ignored", img, bl, ignore=region_map(cab, cfg))
        v2, d2, _ = run("not ignored", img, bl, ignore=region_map(far, cfg))
        v3, _, _ = run("flood ignored box", flood(bytearray(e)), bl, ignore=region_map(cab, cfg))
        _check(res, "--ignore box hides only its light", v1 == DARK and v2 == LIGHT and v3 == LIGHT,
               f"dots in box {info1}; box elsewhere -> {v2}({d2}); flood -> {v3}")

    if "dark_720p_green_corner_150022.jpg" in dec and "lit_720p_tower_green_144830.jpg" in dec:
        # A box in the 1280x720 camera's own pixels hides the green object at the edge,
        # and leaves green laser light on the tower counted.
        corner = region_map(parse_rois(["corner=1232,0,48,64"], "1280x720", cfg), cfg)
        v1, _, info1 = run("corner", dec["dark_720p_green_corner_150022.jpg"], bl, ignore=corner)
        v2, d2, _ = run("tower", dec["lit_720p_tower_green_144830.jpg"], bl, ignore=corner)
        _check(res, "--ignore in 1280x720 pixels", v1 == DARK and v2 == LIGHT,
               f"green corner {info1}; tower light -> {v2}({d2})")

    wbase = [dec[n] for n in WATCH_BASELINE if n in dec]
    if len(wbase) == len(WATCH_BASELINE):
        wbl = Baseline.build(wbase, cfg, source="fixtures 720p")
        tower = parse_rois([WATCH_BOX[0]], WATCH_BOX[1], cfg)

        def wrun(img, w):
            m = analyze(bytes(img), cfg, wbl, watch=w)
            v, d = judge(m, cfg, wbl)
            x = m["watch"][0] if m.get("watch") else None
            return v, d, (f"-> {v}{f'({d})' if d else ''} light={m['light_px']} "
                          + (f"tower {x['chan']}{x['chroma']:+.0f}/Y{x['rise']:+.0f}" if x else "no watch"))

        print(f"  (1280x720 view, own baseline, --watch {WATCH_BOX[0]} at {WATCH_BOX[1]})")
        for name, want, want_detail in WATCH_CASES:
            if name in dec:
                v, d, info = wrun(dec[name], Watch(tower, cfg, wbl))
                _check(res, f"watch: {name}", v == want and (want_detail is None or d == want_detail), info)
        off = [wrun(dec[n], None)[0] for n in ("lit_720p_colour_balance_144912.jpg",
                                               "lit_720p_magenta_tower_145144.jpg") if n in dec]
        _check(res, "colour frames without --watch", off == [DARK, DARK],
               f"-> {', '.join(off)} (green-only, the gap --watch closes)")

        # Rolling reference: a sun patch warming the tower over 5 minutes (one sample
        # every 5 s) never reads lit; the same end frame against the fixed learned
        # reference does; magenta light arriving on top of the warmed tower still does.
        w = Watch(tower, cfg, wbl)
        frame = dec["dark_720p_base_c.jpg"]
        lit_during, end = [], frame
        for step in range(61):
            end = tint(frame, w.idx[0], (0.8 * step, 0.4 * step, 0.1 * step))
            x = w.measure(*channels(bytes(end)))[0]
            if x["lit"]:
                lit_during.append(step)
            w.update(step * 5.0, LIGHT if x["lit"] else DARK)
        fixed = Watch(tower, cfg, wbl).measure(*channels(bytes(end)))[0]
        step_up = w.measure(*channels(bytes(tint(end, w.idx[0], (30, 0, 55)))))[0]
        _check(res, "watch: rolling reference",
               not lit_during and fixed["lit"] and step_up["lit"],
               f"5 min warm drift (R+48 G+24) lit at steps {lit_during or 'none'}; same frame vs "
               f"fixed reference {fixed['chan']}{fixed['chroma']:+.0f} lit={fixed['lit']}; magenta "
               f"step after drift {step_up['chan']}{step_up['chroma']:+.0f} lit={step_up['lit']}")

    # Without any baseline only floods and very large green areas count, so the
    # always-on LED glow on its own must read DARK.
    for name, want in (("dark_led_a.jpg", DARK), ("dark_led_e.jpg", DARK),
                       ("dark_ledglow_armed.jpg", DARK), ("dark_720p_leds_143417.jpg", DARK),
                       ("lit_flood_closeup.jpg", LIGHT), ("lit_flood_1254.jpg", LIGHT),
                       ("lit_720p_tower_green_144830.jpg", LIGHT)):
        if name in dec:
            v, d, info = run(name, dec[name], None)
            _check(res, f"{name} without baseline", v == want, info)
    return res


def run_selftest(cfg: Cfg) -> int:
    t0 = time.monotonic()
    res = selftest_synthetic(cfg) + selftest_fixtures(cfg)
    bad = [n for n, ok, _ in res if not ok]
    print(f"selftest: {len(res) - len(bad)}/{len(res)} passed in {time.monotonic() - t0:.1f}s"
          + (f"; FAILED: {', '.join(bad)}" if bad else ""))
    return 1 if bad else 0


# --------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="camwatch.py",
        description="Read-only laser light detector for the LaserCube webcam stream.",
        epilog="Exit codes (--once, --files): 0 DARK, 1 LIGHT, 2 CAMERA MOVED or NO SIGNAL.")
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--once", action="store_true", help="judge one frame, print it, exit with its code")
    mode.add_argument("--learn", action="store_true", help="learn a dark baseline, save it, exit")
    mode.add_argument("--selftest", action="store_true", help="run synthetic and fixture tests (no network)")
    mode.add_argument("--files", nargs="+", metavar="JPG", help="judge local JPEG files instead of the stream")
    p.add_argument("--url", default=DEFAULT_URL, help=f"MJPEG stream or JPEG URL (default {DEFAULT_URL})")
    p.add_argument("--interval", type=float, default=2.0, help="seconds between samples (default 2)")
    p.add_argument("--duration", type=float, default=0, help="stop watching after this many seconds")
    p.add_argument("--count", type=int, default=0, help="stop watching after this many samples")
    p.add_argument("--timeout", type=float, default=8.0, help="HTTP timeout per frame (default 8 s)")
    p.add_argument("--retries", type=int, default=3, help="--once: fetch attempts before NO SIGNAL")
    p.add_argument("--out", default=DEFAULT_OUT, help="output directory for the log and saved frames")
    p.add_argument("--log", default=None, help="JSON-lines log path (default OUT/camwatch.jsonl)")
    p.add_argument("--baseline", default=None, help="baseline file (default OUT/baseline.json)")
    p.add_argument("--baseline-from", nargs="+", metavar="JPG", help="--files: learn the baseline from these JPEGs")
    p.add_argument("--no-baseline", action="store_true", help="do not load or save a baseline file")
    p.add_argument("--relearn", action="store_true", help="watch: ignore a saved baseline and learn a new one")
    p.add_argument("--learn-frames", type=int, default=5, help="frames in a baseline (default 5)")
    p.add_argument("--learn-interval", type=float, default=1.0, help="seconds between learning frames (default 1)")
    p.add_argument("--relearn-after", type=int, default=0,
                   help="watch: re-learn automatically after this many settled CAMERA MOVED frames "
                        "(default 0 = never; a re-learn masks anything steady, a lit beam included)")
    p.add_argument("--no-save", action="store_true", help="do not save frames")
    p.add_argument("--json", action="store_true", help="also print the JSON record (--once, --files)")
    p.add_argument("--roi", action="append", metavar="[NAME=]X,Y,W,H",
                   help="region to focus on (repeat, or separate with ';'): source-frame pixels "
                        "(see --frame-size) or 0-1 fractions. Beams and dots then count only "
                        "inside the ROIs; flood and camera-move stay frame-wide. Per-ROI stats "
                        "go into the JSON record and log")
    p.add_argument("--ignore", action="append", metavar="[NAME=]X,Y,W,H",
                   help="region whose light never counts (repeat, or separate with ';'; same "
                        "coordinates as --roi), e.g. a lamp or screen in view. The LED zone "
                        "around the cube's learned hot spot is automatic (see --led-reach)")
    p.add_argument("--watch", action="append", metavar="[NAME=]X,Y,W,H",
                   help="surface the beam lands on (repeat, or separate with ';'; same coordinates "
                        "as --roi), e.g. the tower behind the cube: coloured light of any colour "
                        "there makes LIGHT(glow), against a rolling dark reference "
                        "(see --watch-chroma, --watch-luma, --roll-s)")
    p.add_argument("--frame-size", default="1920x1080",
                   help="source frame size that ROI, ignore and watch coordinates refer to "
                        "(default 1920x1080; the 2026-12-17 camera sends 1280x720)")
    t = p.add_argument_group("thresholds (see README)")
    for f in fields(Cfg):
        if f.name in ("width", "height", "block_w", "block_h"):
            continue
        t.add_argument("--" + f.name.replace("_", "-"), type=type(f.default), default=None,
                       metavar=type(f.default).__name__.upper(), help=f"default {f.default}")
    return p


def main(argv=None) -> int:
    args = build_parser().parse_args(argv)
    cfg = Cfg(**{f.name: getattr(args, f.name) for f in fields(Cfg)
                 if getattr(args, f.name, None) is not None})
    args.out = os.path.abspath(os.path.expanduser(args.out))
    try:
        args.rois = parse_rois(args.roi, args.frame_size, cfg)
        args.ignore_map = region_map(parse_rois(args.ignore, args.frame_size, cfg), cfg)
        args.watch_regions = parse_rois(args.watch, args.frame_size, cfg)
    except ValueError as e:
        build_parser().error(str(e).replace("--roi", "--roi/--ignore/--watch"))
    if args.baseline is None:
        args.baseline = os.path.join(args.out, "baseline.json")
    if args.selftest:
        return run_selftest(cfg)
    if args.files:
        return run_files(args, cfg)
    if args.learn:
        return run_learn(args, cfg)
    if args.once:
        return run_once(args, cfg)
    try:
        return run_watch(args, cfg)
    except KeyboardInterrupt:
        print("\nstopped", flush=True)
        return 0


if __name__ == "__main__":
    sys.exit(main())
