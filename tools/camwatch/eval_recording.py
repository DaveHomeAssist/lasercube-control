#!/usr/bin/env python3
"""Replay camrec recordings through camwatch and score the verdicts against ground truth.

    python3 eval_recording.py fixtures/recordings-20261217.truth.json [--dir DIR]
                              [--interval 2] [--camwatch OTHER/camwatch.py] [--misses N]

The truth file names the recordings (an .mp4 plus camrec's per-frame UTC .csv, looked
for in --dir, default ~/Library/Mobile Documents/com~apple~CloudDocs/LaserCube
Recordings), the frames to learn the dark baseline from, the --watch regions and the
UTC intervals with the verdict each must read. Frames are taken --interval seconds
apart, as the watcher samples the stream (0 = every frame), and judged in order, so the
rolling watch reference behaves as it does live. --camwatch scores another version of
camwatch.py (for example origin/main's) on the same samples. Exit 0 when every scored
interval reaches its share of wanted verdicts. Needs ffmpeg; stdlib only.
"""

from __future__ import annotations

import argparse
import csv
import importlib.util
import json
import os
import shutil
import subprocess
import sys
from datetime import datetime

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_DIR = "~/Library/Mobile Documents/com~apple~CloudDocs/LaserCube Recordings"


def load_camwatch(path: str):
    spec = importlib.util.spec_from_file_location("camwatch_eval", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def frames(mp4: str, cw, cfg):
    """Yield packed RGB24 frames at the analysis size, as camwatch's decode makes them."""
    cmd = [shutil.which("ffmpeg") or "ffmpeg", "-hide_banner", "-loglevel", "error", "-i", mp4,
           "-vf", f"scale={cfg.width}:{cfg.height}", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]
    size = cfg.npx * 3
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        while True:
            buf = p.stdout.read(size)
            if len(buf) < size:
                return
            yield buf
    finally:  # also when the caller stops early
        p.kill()
        p.wait()


def utc_times(csv_path: str) -> list[datetime]:
    with open(csv_path, newline="") as f:
        return [datetime.fromisoformat(row["utc"]) for row in csv.DictReader(f)]


def hms(t: datetime) -> str:
    return t.strftime("%H:%M:%S.%f")[:11]


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("truth")
    ap.add_argument("--dir", default=DEFAULT_DIR, help="folder with the recordings")
    ap.add_argument("--interval", type=float, default=2.0, help="seconds between samples (0 = every frame)")
    ap.add_argument("--camwatch", default=os.path.join(HERE, "camwatch.py"), help="camwatch.py to score")
    ap.add_argument("--misses", type=int, default=12, help="misjudged samples to list per interval")
    a = ap.parse_args(argv)

    cw = load_camwatch(a.camwatch)
    cfg = cw.Cfg()
    with open(a.truth) as f:
        truth = json.load(f)
    rdir = os.path.expanduser(a.dir)
    has_watch = hasattr(cw, "Watch")
    regions = cw.parse_rois(truth.get("watch") or [], truth.get("frame_size", "1920x1080"), cfg)

    # Dark baseline from the named frames of the learning recording.
    learn = truth["learn"]
    times = utc_times(os.path.join(rdir, learn["recording"] + ".csv"))
    want_t = list(learn["at"])
    picks, base = {}, []
    for i, t in enumerate(times):
        for w in want_t:
            if w not in picks and hms(t) >= w:
                picks[w] = i
    for i, rgb in enumerate(frames(os.path.join(rdir, learn["recording"] + ".mp4"), cw, cfg)):
        if i in picks.values():
            base.append(rgb)
        if len(base) == len(picks):
            break
    bl = cw.Baseline.build(base, cfg, source="recording")
    print(cw.describe_baseline(bl, f"{learn['recording']} at {', '.join(want_t)}"))
    watch = cw.Watch(regions, cfg, bl) if has_watch and regions else None
    if watch is not None:
        print(cw.describe_watch(watch))
    elif regions:
        print("this camwatch has no --watch: regions ignored")

    rows, ok_all = [], True
    for name, spans in truth["recordings"].items():
        times = utc_times(os.path.join(rdir, name + ".csv"))
        if watch is not None:
            watch.hist.clear()  # each recording starts from the baseline again
        tally = [dict(n=0, hits=0, verdicts={}, misses=[]) for _ in spans]
        last = None
        for i, rgb in enumerate(frames(os.path.join(rdir, name + ".mp4"), cw, cfg)):
            if i >= len(times):
                break
            t = times[i]
            if last is not None and (t - last).total_seconds() < a.interval:
                continue
            last = t
            m = cw.analyze(rgb, cfg, bl, watch=watch) if watch is not None else cw.analyze(rgb, cfg, bl)
            verdict, detail = cw.judge(m, cfg, bl)
            if watch is not None:
                watch.update(t.timestamp(), verdict)
            clock = hms(t)
            for span, tl in zip(spans, tally):
                if span["from"] <= clock < span["to"]:
                    tl["n"] += 1
                    key = verdict + (f"({detail})" if verdict == cw.LIGHT and detail else "")
                    tl["verdicts"][key] = tl["verdicts"].get(key, 0) + 1
                    if verdict == span.get("want"):
                        tl["hits"] += 1
                    elif span.get("want") and len(tl["misses"]) < a.misses:
                        w = m.get("watch") or []
                        tl["misses"].append(f"{clock} {key}" + "".join(
                            f" {x['name']}:{x['chan']}{x['chroma']:+.0f}/Y{x['rise']:+.0f}" for x in w))
        for span, tl in zip(spans, tally):
            want = span.get("want")
            share = tl["hits"] / tl["n"] if tl["n"] else 0.0
            ok = want is None or (tl["n"] > 0 and share >= span.get("min", 1.0))
            ok_all &= ok
            rows.append((name[-7:], f"{span['from'][:8]}-{span['to'][:8]}", want or "-",
                         f"{share:.0%}" if want else "", tl["n"],
                         ", ".join(f"{k} {v}" for k, v in sorted(tl["verdicts"].items(), key=lambda kv: -kv[1])),
                         "ok" if ok else "FAIL", span.get("why", ""), tl["misses"]))

    print(f"\n{os.path.relpath(a.camwatch)}, one sample every {a.interval:g} s\n")
    print("| Rec | UTC | Want | Hit | Samples | Verdicts | Result | What |")
    print("|---|---|---|---|---|---|---|---|")
    for r in rows:
        print("| " + " | ".join(str(x) for x in r[:8]) + " |")
    for r in rows:
        if r[8]:
            print(f"\n{r[0]} {r[1]} misses: " + "; ".join(r[8]))
    return 0 if ok_all else 1


if __name__ == "__main__":
    sys.exit(main())
