#!/usr/bin/env python3
"""
Step brightness through a list via the lasercube-control HTTP API and record
live telemetry (peak R/G/B bytes, lit fraction, verdict, optional camwatch
verdict) to CSV.

Python 3 stdlib only. Always POSTs /api/blackout on exit, Ctrl-C, or error.
"""

from __future__ import annotations

import argparse
import base64
import csv
import http.client
import json
import signal
import subprocess
import sys
import time
from pathlib import Path
from typing import Any
from urllib.parse import urlparse


HEARTBEAT_INTERVAL_SEC = 0.3
LIVE_SAMPLE_INTERVAL_SEC = 0.5
DEFAULT_STEPS = "0.25,0.35,0.45,0.55,0.65,0.75,0.85,1.0"

VALID_PATTERNS = {
    "blank",
    "test_grid",
    "circle",
    "horizon_fan",
    "tunnel",
    "liquid_sheet",
    "polygon",
    "rgb_bars",
    "vector_text",
    "clip",
}


class SweepAborted(Exception):
    """Raised when SIGINT or SIGTERM interrupts the sweep."""


class ApiClient:
    """Minimal stdlib HTTP client with strict Host, Origin, and JSON headers."""

    def __init__(self, host: str, port: int, timeout: float = 3.0) -> None:
        self.host = host
        self.port = port
        self.timeout = timeout
        self.host_header = f"{host}:{port}"
        self.origin_header = f"http://{host}:{port}"

    def _headers(self) -> dict[str, str]:
        return {
            "Host": self.host_header,
            "Origin": self.origin_header,
            "Content-Type": "application/json",
        }

    def request(self, method: str, path: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
        body = b""
        if method == "POST":
            body = json.dumps(payload if payload is not None else {}).encode("utf-8")
        conn = http.client.HTTPConnection(self.host, self.port, timeout=self.timeout)
        try:
            conn.request(method, path, body=body, headers=self._headers())
            resp = conn.getresponse()
            raw = resp.read()
            if resp.status < 200 or resp.status >= 300:
                text = raw.decode("utf-8", errors="replace").strip()
                raise RuntimeError(f"{method} {path} failed with HTTP {resp.status}: {text}")
            if not raw:
                return {}
            return json.loads(raw.decode("utf-8"))
        finally:
            conn.close()

    def get(self, path: str) -> dict[str, Any]:
        return self.request("GET", path)

    def post(self, path: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
        return self.request("POST", path, payload)

    def safe_blackout(self) -> None:
        """Best-effort blackout that never raises."""
        try:
            self.post("/api/blackout", {})
        except Exception as exc:
            print(f"[warn] POST /api/blackout failed: {exc}", file=sys.stderr)


def resolve_endpoint(base: str | None, port: int | None) -> tuple[str, int]:
    if base:
        parsed = urlparse(base if "://" in base else f"http://{base}")
        host = parsed.hostname or "127.0.0.1"
        resolved_port = port if port is not None else (parsed.port or 8766)
        return host, resolved_port
    return "127.0.0.1", (port if port is not None else 8766)


def parse_steps(raw: str) -> list[float]:
    steps: list[float] = []
    for part in raw.split(","):
        item = part.strip()
        if not item:
            continue
        val = float(item)
        if not (0.0 <= val <= 1.0):
            raise ValueError(f"step brightness {val} out of range 0.0..=1.0")
        steps.append(val)
    if not steps:
        raise ValueError("at least one brightness step is required")
    return steps


def make_solid_colour_svg(colour: str) -> str:
    stroke = "#00ff00" if colour == "green" else "#ffffff"
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">'
        f'<path d="M 15 15 L 85 15 L 85 85 L 15 85 Z" stroke="{stroke}" fill="none"/>'
        f'<path d="M 25 50 L 75 50" stroke="{stroke}" fill="none"/>'
        f'<path d="M 50 25 L 50 75" stroke="{stroke}" fill="none"/>'
        "</svg>"
    )


def upload_colour_clip(client: ApiClient, colour: str) -> None:
    svg_bytes = make_solid_colour_svg(colour).encode("utf-8")
    b64 = base64.b64encode(svg_bytes).decode("ascii")
    client.post(
        "/api/clip",
        {
            "action": "load",
            "files": [{"name": f"sweep_{colour}.svg", "data": b64}],
        },
    )


def apply_brightness_and_pattern(
    client: ApiClient, brightness: float, pattern: str
) -> dict[str, Any]:
    state = client.get("/api/state")
    safety = dict(state["safety"])
    safety["brightness_cap"] = brightness
    return client.post("/api/config", {"safety": safety, "pattern": pattern})


def run_camwatch_once(client: ApiClient, cam_url: str) -> tuple[str, int]:
    """Run ../camwatch/camwatch.py --once --json while keeping heartbeats alive."""
    script = Path(__file__).resolve().parent.parent / "camwatch" / "camwatch.py"
    if not script.is_file():
        return f"MISSING_CAMWATCH({script})", -1

    cmd = [sys.executable, str(script), "--once", "--json", "--url", cam_url]
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    last_hb = 0.0
    try:
        while proc.poll() is None:
            now = time.monotonic()
            if now - last_hb >= HEARTBEAT_INTERVAL_SEC:
                client.post("/api/heartbeat", {})
                last_hb = now
            time.sleep(0.05)
        stdout, stderr = proc.communicate(timeout=2.0)
    except Exception:
        proc.kill()
        raise

    exit_code = proc.returncode if proc.returncode is not None else -1
    verdict = ""
    for line in reversed(stdout.splitlines()):
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith("{") and stripped.endswith("}"):
            try:
                rec = json.loads(stripped)
                verdict = str(rec.get("verdict", "")).strip()
                if verdict:
                    break
            except json.JSONDecodeError:
                pass
        if not verdict:
            verdict = stripped
    if not verdict and stderr.strip():
        verdict = stderr.strip().splitlines()[-1]
    return verdict or f"EXIT_{exit_code}", exit_code


def hold_and_sample(
    client: ApiClient, hold_secs: float
) -> tuple[int, int, int, float, str, int]:
    """Hold for hold_secs, posting heartbeat every 0.3 s and sampling /api/live every 0.5 s."""
    t_start = time.monotonic()
    t_end = t_start + max(0.0, hold_secs)
    next_hb = t_start
    next_live = t_start

    peak_r = 0
    peak_g = 0
    peak_b = 0
    max_lit_fraction = 0.0
    last_verdict = ""
    sample_count = 0

    while True:
        now = time.monotonic()
        if now >= next_hb:
            client.post("/api/heartbeat", {})
            next_hb = now + HEARTBEAT_INTERVAL_SEC
        if now >= next_live:
            live = client.get("/api/live")
            sample_count += 1
            peak_r = max(peak_r, int(live.get("peak_r", 0)))
            peak_g = max(peak_g, int(live.get("peak_g", 0)))
            peak_b = max(peak_b, int(live.get("peak_b", 0)))
            max_lit_fraction = max(max_lit_fraction, float(live.get("lit_fraction", 0.0)))
            last_verdict = str(live.get("verdict", ""))
            next_live = now + LIVE_SAMPLE_INTERVAL_SEC
        if now >= t_end:
            break
        sleep_for = min(next_hb - now, next_live - now, t_end - now)
        if sleep_for > 0:
            time.sleep(min(sleep_for, 0.05))

    return peak_r, peak_g, peak_b, max_lit_fraction, last_verdict, sample_count


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Sweep LaserCube brightness via HTTP API and record /api/live telemetry to CSV."
    )
    parser.add_argument(
        "--base",
        default=None,
        help="Server base URL (e.g. http://127.0.0.1:8766). Overrides host and default port.",
    )
    parser.add_argument(
        "--port",
        type=int,
        default=None,
        help="Server HTTP port (default: 8766 when --base is omitted).",
    )
    parser.add_argument(
        "--steps",
        default=DEFAULT_STEPS,
        help=f"Comma-separated brightness caps in 0.0..=1.0 (default: {DEFAULT_STEPS}).",
    )
    parser.add_argument(
        "--hold",
        type=float,
        default=3.0,
        help="Seconds to hold each brightness step (default: 3.0).",
    )
    parser.add_argument(
        "--pattern",
        default=None,
        choices=sorted(VALID_PATTERNS),
        help="Pattern name for /api/config (default: clip when --colour is set, else test_grid).",
    )
    parser.add_argument(
        "--colour",
        choices=["green", "white"],
        default=None,
        help="Upload a solid green (#00ff00) or white (#ffffff) SVG clip and use it when --pattern is clip or omitted.",
    )
    parser.add_argument(
        "--out",
        default="threshold_sweep.csv",
        help="Output CSV file path (default: threshold_sweep.csv).",
    )
    parser.add_argument(
        "--cam",
        default=None,
        help="Optional webcam URL; runs ../camwatch/camwatch.py --once after each step.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    steps = parse_steps(args.steps)
    host, port = resolve_endpoint(args.base, args.port)
    client = ApiClient(host, port)

    pattern = args.pattern
    if pattern is None:
        pattern = "clip" if args.colour else "test_grid"

    def _on_signal(signum: int, _frame: Any) -> None:
        raise SweepAborted(f"Interrupted by signal {signum}")

    prev_int = signal.signal(signal.SIGINT, _on_signal)
    prev_term = signal.signal(signal.SIGTERM, _on_signal)

    rows: list[dict[str, Any]] = []
    out_path = Path(args.out)

    try:
        state = client.get("/api/state")
        allow_usb = bool(state.get("allow_usb", False))
        usb_connected = bool(state.get("usb", {}).get("connected", False))
        print(
            f"[init] target=http://{host}:{port} allow_usb={allow_usb} "
            f"usb_connected={usb_connected} pattern={pattern} colour={args.colour or '-'} "
            f"steps={steps} hold={args.hold}s"
        )

        if allow_usb and not usb_connected:
            print("[init] allow_usb is true and USB is disconnected -> POST /api/usb/connect")
            state = client.post("/api/usb/connect", {})
            if not state.get("usb", {}).get("connected", False):
                err = state.get("usb", {}).get("last_error") or "unknown USB connect error"
                raise RuntimeError(f"USB connect failed: {err}")

        if args.colour and pattern == "clip":
            print(f"[init] uploading solid {args.colour} SVG clip via POST /api/clip")
            upload_colour_clip(client, args.colour)

        # Set initial brightness and pattern before arming
        apply_brightness_and_pattern(client, steps[0], pattern)

        # Two-step arm -> laser_on
        client.post("/api/arm_step", {})
        live_state = client.post("/api/laser_on", {})
        if live_state.get("output_state") != "laser_on":
            raise RuntimeError(
                f"Expected output_state=laser_on after /api/laser_on, got {live_state.get('output_state')!r}"
            )
        print("[live] output_state=laser_on")

        for idx, brightness in enumerate(steps, start=1):
            updated = apply_brightness_and_pattern(client, brightness, pattern)
            if updated.get("output_state") != "laser_on":
                raise RuntimeError(
                    f"Output left laser_on at step {idx} ({brightness:.2f}): {updated.get('output_state')!r}"
                )

            peak_r, peak_g, peak_b, lit_frac, verdict, sample_count = hold_and_sample(
                client, args.hold
            )

            cam_verdict = ""
            cam_exit = ""
            if args.cam:
                cv, rc = run_camwatch_once(client, args.cam)
                cam_verdict = cv
                cam_exit = str(rc)

            after_state = client.get("/api/state")
            row = {
                "step": idx,
                "brightness": f"{brightness:.3f}",
                "pattern": pattern,
                "colour": args.colour or "",
                "peak_r": peak_r,
                "peak_g": peak_g,
                "peak_b": peak_b,
                "lit_fraction": f"{lit_frac:.4f}",
                "verdict": verdict,
                "cam_verdict": cam_verdict,
                "cam_exit_code": cam_exit,
                "live_samples": sample_count,
                "output_state": after_state.get("output_state", ""),
            }
            rows.append(row)
            cam_note = f" cam={cam_verdict}" if args.cam else ""
            print(
                f"[step {idx}/{len(steps)}] cap={brightness:.2f} "
                f"peak_rgb=({peak_r},{peak_g},{peak_b}) lit={lit_frac:.3f} "
                f"samples={sample_count} verdict={verdict!r}{cam_note}"
            )

        return 0
    except SweepAborted as exc:
        print(f"[abort] {exc}", file=sys.stderr)
        return 130
    except Exception as exc:
        print(f"[error] {exc}", file=sys.stderr)
        return 1
    finally:
        client.safe_blackout()
        print("[done] POST /api/blackout sent")
        if rows:
            out_path.parent.mkdir(parents=True, exist_ok=True)
            fieldnames = [
                "step",
                "brightness",
                "pattern",
                "colour",
                "peak_r",
                "peak_g",
                "peak_b",
                "lit_fraction",
                "verdict",
                "cam_verdict",
                "cam_exit_code",
                "live_samples",
                "output_state",
            ]
            with out_path.open("w", newline="", encoding="utf-8") as fh:
                writer = csv.DictWriter(fh, fieldnames=fieldnames)
                writer.writeheader()
                writer.writerows(rows)
            print(f"[done] wrote {len(rows)} rows to {out_path}")
        signal.signal(signal.SIGINT, prev_int)
        signal.signal(signal.SIGTERM, prev_term)


if __name__ == "__main__":
    raise SystemExit(main())
