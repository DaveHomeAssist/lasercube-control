#!/usr/bin/env python3
"""Match a session's step times against camwatch verdicts: one LIGHT/DARK row per step.

    python3 camwatch_match.py camwatch.jsonl timeline.txt [--lag 0.5] [--min-window 1.0]
                              [--grep REGEX] [--csv out.csv]

timeline.txt is the walkthrough runner's timeline ("2026-12-17 14:29:54Z   67.1s  message")
or any log whose lines start with an ISO time ("2026-12-17T14:29:54Z message"; a UTC
offset is fine). Each step's window runs from its time to the next step's, shifted by
--lag (camera and camwatch delay) and stretched to at least --min-window seconds.
camwatch.jsonl lines with no "verdict" (baseline events) are skipped. Stdlib only.

Result per step: LIGHT (every verdict lit), DARK (every verdict dark), MIXED,
UNUSABLE (only NO SIGNAL / CAMERA MOVED) or NO DATA (no verdict in the window).
Read-only: it never talks to the cube or the engine.
"""
from __future__ import annotations

import argparse
import csv
import json
import re
import sys
from bisect import bisect_left
from datetime import datetime, timezone

RUNNER = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)Z\s+([\d.]+)s  (\S.*)$")
RUNNER_ANY = re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\dZ\s+[\d.]+s ")
ISO = re.compile(r"^(\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:?\d\d)?)\s+(\S.*)$")


def parse_ts(s: str) -> float:
    s = s.strip().replace(" ", "T", 1)
    if s.endswith("Z"):
        s = s[:-1] + "+00:00"
    d = datetime.fromisoformat(s)
    if d.tzinfo is None:
        d = d.replace(tzinfo=timezone.utc)
    return d.timestamp()


def read_verdicts(path: str) -> list[tuple[float, str, int]]:
    out = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                rec = json.loads(line)
                if "verdict" not in rec or "ts" not in rec:
                    continue
                out.append((parse_ts(rec["ts"]), str(rec["verdict"]), int(rec.get("peak") or 0)))
            except (ValueError, TypeError):
                continue
    out.sort(key=lambda r: r[0])
    return out


def read_steps(path: str) -> list[tuple[float, str]]:
    steps: list[tuple[float, str]] = []
    base = None  # (wall at the first runner line, its elapsed seconds): sub-second step times
    with open(path, encoding="utf-8-sig", errors="replace") as f:
        for line in f:
            line = line.rstrip("\n")
            m = RUNNER.match(line)
            if m:
                wall, secs = parse_ts(m.group(1) + "Z"), float(m.group(2))
                if base is None:
                    base = (wall, secs)
                steps.append((base[0] + secs - base[1], m.group(3)))
                continue
            if base is not None or RUNNER_ANY.match(line):
                continue  # a runner answer line ("  -> Yes") belongs to the step above
            m = ISO.match(line)
            if m:
                steps.append((parse_ts(m.group(1)), m.group(2)))
    return steps


def classify(v: str) -> str:
    if v.startswith("LIGHT"):
        return "LIGHT"
    if v == "DARK":
        return "DARK"
    return "OTHER"


def match(verdicts, steps, lag=0.5, min_window=1.0):
    times = [v[0] for v in verdicts]
    rows = []
    for i, (t, msg) in enumerate(steps):
        nxt = steps[i + 1][0] if i + 1 < len(steps) else t + min_window
        start, end = t + lag, max(nxt, t + min_window) + lag
        lo, hi = bisect_left(times, start), bisect_left(times, end)
        win = verdicts[lo:hi]
        kinds = [classify(v[1]) for v in win]
        lit, dark = kinds.count("LIGHT"), kinds.count("DARK")
        if not win:
            result = "NO DATA"
        elif lit and not dark:
            result = "LIGHT"
        elif dark and not lit:
            result = "DARK"
        elif lit and dark:
            result = "MIXED"
        else:
            result = "UNUSABLE"
        rows.append({
            "utc": datetime.fromtimestamp(t, timezone.utc).strftime("%H:%M:%S.%f")[:-5],
            "step": msg,
            "cam": result,
            "light": lit,
            "dark": dark,
            "other": len(kinds) - lit - dark,
            "peak": max((v[2] for v in win), default=0),
            "last": win[-1][1] if win else "",
        })
    return rows


def markdown(rows) -> str:
    out = ["| UTC | Step | Cam | Lit / dark / other | Peak | Last verdict |", "|---|---|---|---|---|---|"]
    for r in rows:
        step = r["step"].replace("|", "/")
        if len(step) > 110:
            step = step[:107] + "..."
        out.append(f"| {r['utc']} | {step} | {r['cam']} | {r['light']} / {r['dark']} / {r['other']} | {r['peak']} | {r['last']} |")
    return "\n".join(out)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("camwatch")
    ap.add_argument("timeline")
    ap.add_argument("--lag", type=float, default=0.5, help="seconds the camera verdict trails the step (default 0.5)")
    ap.add_argument("--min-window", type=float, default=1.0, help="shortest window per step in seconds (default 1.0)")
    ap.add_argument("--grep", default="", help="only steps whose message matches this regex")
    ap.add_argument("--csv", default="", help="also write the rows to this CSV file")
    a = ap.parse_args(argv)
    verdicts, steps = read_verdicts(a.camwatch), read_steps(a.timeline)
    if not steps:
        print(f"no timestamped steps in {a.timeline}", file=sys.stderr)
        return 1
    rows = match(verdicts, steps, a.lag, a.min_window)
    if a.grep:
        rx = re.compile(a.grep)
        rows = [r for r in rows if rx.search(r["step"])]
    print(markdown(rows))
    counts = {k: sum(r["cam"] == k for r in rows) for k in ("LIGHT", "DARK", "MIXED", "UNUSABLE", "NO DATA")}
    print("\n" + " · ".join(f"{k} {v}" for k, v in counts.items()) + f" · {len(verdicts)} verdicts, {len(rows)} steps")
    if a.csv:
        with open(a.csv, "w", newline="", encoding="utf-8") as f:
            w = csv.DictWriter(f, fieldnames=list(rows[0].keys()) if rows else ["utc"])
            w.writeheader()
            w.writerows(rows)
    return 0


if __name__ == "__main__":
    sys.exit(main())
