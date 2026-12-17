#!/usr/bin/env python3
"""
v1.5 exit-gate simulator stress harness (T116).

Drives synthetic 140 BPM audio beats, Art-Net 4 DMX at 44 Hz, and MIDI/OSC CC
sweeps concurrently against `lasercube-control serve` in simulator mode at 25 kpps.
Logs buffer underruns (frame build > 16 ms budget), frame-build timings, and
every safety event. Never enables USB output (`--allow-usb` is never passed).

Usage:
  python3 tools/stress/stress_harness.py --minutes 1
  python3 tools/stress/stress_harness.py --minutes 30 --out docs/verification/stress-30m
"""

import argparse
import json
import math
import os
import pathlib
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request


def build_artnet_dmx(universe: int, sequence: int, slots: bytes) -> bytes:
    header = b"Art-Net\x00"
    opcode = struct.pack("<H", 0x5000)
    prot_ver = struct.pack(">H", 14)
    seq_phys = struct.pack("BB", sequence & 0xFF, 0)
    sub_uni = universe & 0xFF
    net = (universe >> 8) & 0x7F
    uni_bytes = struct.pack("BB", sub_uni, net)
    length = struct.pack(">H", len(slots))
    return header + opcode + prot_ver + seq_phys + uni_bytes + length + slots


def osc_pad(data: bytes) -> bytes:
    rem = len(data) % 4
    return data + (b"\x00" * (4 - rem if rem else 0))


def build_osc_float(addr: str, val: float) -> bytes:
    return osc_pad(addr.encode("ascii") + b"\x00") + osc_pad(b",f\x00") + struct.pack(">f", val)


def http_get_json(base: str, path: str, timeout: float = 2.0):
    with urllib.request.urlopen(base + path, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def http_post_json(base: str, path: str, payload: dict, timeout: float = 2.0):
    data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(
        base + path,
        data=data,
        method="POST",
        headers={"Content-Type": "application/json", "Origin": base},
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.status


def main() -> int:
    ap = argparse.ArgumentParser(description="LaserCube v1.5 simulator stress harness (T116)")
    ap.add_argument("--bin", default="target/debug/lasercube-control", help="Path to lasercube-control binary")
    ap.add_argument("--port", type=int, default=28795, help="Spare HTTP port for simulator")
    ap.add_argument("--osc-port", type=int, default=29795, help="Spare UDP OSC port for simulator")
    ap.add_argument("--minutes", type=float, default=1.0, help="Duration in minutes (30 for v1.5 gate, 1 in CI)")
    ap.add_argument("--seconds", type=float, default=None, help="Override duration in seconds (for quick local checks)")
    ap.add_argument("--out", default="", help="Optional output directory for JSON report and safety event log")
    args = ap.parse_args()

    duration_s = args.seconds if args.seconds is not None else args.minutes * 60.0
    if duration_s <= 0:
        print("ERROR: duration must be > 0", file=sys.stderr)
        return 2

    bin_path = pathlib.Path(args.bin)
    if not bin_path.exists():
        print(f"ERROR: binary not found at {bin_path} (build with cargo build first)", file=sys.stderr)
        return 2

    base = f"http://127.0.0.1:{args.port}"
    cmd = [
        str(bin_path),
        "serve",
        "--port", str(args.port),
        "--osc-port", str(args.osc_port),
        "--dmx", "artnet",
        "--dmx-universe", "0",
        "--dmx-address", "1",
        "--dmx-bind", "127.0.0.1",
    ]
    print(f"[stress] starting simulator: {' '.join(cmd)}")
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    stop_ev = threading.Event()
    stats = {
        "duration_target_s": duration_s,
        "artnet_packets": 0,
        "audio_140bpm_beats": 0,
        "midi_cc_steps": 0,
        "heartbeats": 0,
        "state_polls": 0,
        "frame_build_us_max": 0,
        "frame_build_budget_us": 16000,
        "underruns": 0,
        "unexpected_blackouts": 0,
        "safety_events": [],
    }

    try:
        # Wait for simulator /api/state
        ready = False
        for _ in range(60):
            try:
                st = http_get_json(base, "/api/state", timeout=1.0)
                if st.get("output_state") == "disarmed" and st.get("allow_usb") is False:
                    ready = True
                    break
            except Exception:
                time.sleep(0.15)
        if not ready:
            print("ERROR: simulator did not become ready on /api/state", file=sys.stderr)
            return 1

        # Configure 25 kpps, 20% master dimmer, and arm simulator (ARM -> LASER ON)
        http_post_json(base, "/api/config", {"pps": 25000})
        http_post_json(base, "/api/heartbeat", {})
        http_post_json(base, "/api/arm_step", {})
        http_post_json(base, "/api/laser_on", {})

        # Thread 1: Heartbeat keeper (every 250 ms)
        def heartbeat_loop():
            while not stop_ev.is_set():
                try:
                    http_post_json(base, "/api/heartbeat", {}, timeout=1.5)
                    stats["heartbeats"] += 1
                except Exception:
                    pass
                stop_ev.wait(0.25)

        # Thread 2: Art-Net 44 Hz sender (16-channel profile)
        def artnet_loop():
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            seq = 1
            t0 = time.monotonic()
            interval = 1.0 / 44.0
            next_t = t0
            while not stop_ev.is_set():
                elapsed = time.monotonic() - t0
                intensity = int(128 + 127 * (0.5 + 0.5 * math.sin(elapsed * 2.0)))
                cue_idx = (int(elapsed // 4.0) % 8) + 1
                slots = bytearray(16)
                slots[0] = 128            # Ch 1: DMX output allowed (32..223)
                slots[1] = intensity      # Ch 2: Intensity gain under master dimmer
                slots[2] = cue_idx * 10   # Ch 3: Cue 1..8
                slots[3] = 0              # Ch 4: Shutter open
                slots[8] = 255            # Ch 9: Size 100%
                slots[9] = 128            # Ch 10: X centre
                slots[10] = 128           # Ch 11: Y centre
                slots[12] = 128           # Ch 13: Speed 1.0x
                pkt = build_artnet_dmx(0, seq, bytes(slots))
                try:
                    sock.sendto(pkt, ("127.0.0.1", 6454))
                    stats["artnet_packets"] += 1
                except OSError:
                    pass
                seq = (seq % 255) + 1
                next_t += interval
                sleep_s = next_t - time.monotonic()
                if sleep_s > 0:
                    stop_ev.wait(sleep_s)
            sock.close()

        # Thread 3: Synthetic 140 BPM audio beat + MIDI/OSC CC fader driver
        def audio_midi_loop():
            osc_sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            beat_interval = 60.0 / 140.0  # 0.42857 s
            t0 = time.monotonic()
            next_beat = t0
            cc_val = 0
            while not stop_ev.is_set():
                # 140 BPM tap/beat event
                try:
                    http_post_json(base, "/api/tempo", {"action": "tap"}, timeout=1.5)
                    stats["audio_140bpm_beats"] += 1
                except Exception:
                    pass
                # Synthetic MIDI CC / OSC dimmer sweep (stays in 0.10..0.30)
                cc_val = (cc_val + 7) % 128
                dim = 0.10 + (cc_val / 127.0) * 0.20
                try:
                    osc_sock.sendto(build_osc_float("/lasercube/dimmer", dim), ("127.0.0.1", args.osc_port))
                    stats["midi_cc_steps"] += 1
                except OSError:
                    pass
                next_beat += beat_interval
                sleep_s = next_beat - time.monotonic()
                if sleep_s > 0:
                    stop_ev.wait(sleep_s)
            osc_sock.close()

        threads = [
            threading.Thread(target=heartbeat_loop, daemon=True),
            threading.Thread(target=artnet_loop, daemon=True),
            threading.Thread(target=audio_midi_loop, daemon=True),
        ]
        for th in threads:
            th.start()

        # Main monitoring loop: poll /api/state and /api/events every 1 s
        start_t = time.monotonic()
        last_rev = 0
        while (time.monotonic() - start_t) < duration_s:
            try:
                st = http_get_json(base, "/api/state", timeout=2.0)
                stats["state_polls"] += 1
                fb = st.get("frame_build_us", {})
                fb_last = int(fb.get("last", 0))
                fb_max = int(fb.get("max", 0))
                budget = int(fb.get("budget", 16000))
                stats["frame_build_budget_us"] = budget
                if fb_max > stats["frame_build_us_max"]:
                    stats["frame_build_us_max"] = fb_max
                if fb_last > budget:
                    stats["underruns"] += 1
                if st.get("output_state") != "laser_on":
                    stats["unexpected_blackouts"] += 1

                ev_resp = http_get_json(base, f"/api/events?since={last_rev}", timeout=2.0)
                for ev in ev_resp.get("events", []):
                    last_rev = max(last_rev, int(ev.get("rev", last_rev)))
                    if ev.get("kind") in ("blackout", "security", "usb", "state"):
                        stats["safety_events"].append(ev)
            except Exception as e:
                stats["underruns"] += 1
                print(f"[stress] poll error: {e}", file=sys.stderr)
            time.sleep(min(1.0, max(0.05, duration_s - (time.monotonic() - start_t))))

        stop_ev.set()
        for th in threads:
            th.join(timeout=2.0)

        # Clean operator blackout at end of run
        try:
            http_post_json(base, "/api/blackout", {}, timeout=2.0)
        except Exception:
            pass

        stats["elapsed_s"] = round(time.monotonic() - start_t, 2)
        summary = (
            f"[stress] DONE in {stats['elapsed_s']}s | "
            f"artnet={stats['artnet_packets']} beats140={stats['audio_140bpm_beats']} "
            f"cc={stats['midi_cc_steps']} polls={stats['state_polls']} | "
            f"frame_build_max={stats['frame_build_us_max']}us/{stats['frame_build_budget_us']}us | "
            f"underruns={stats['underruns']} unexpected_blackouts={stats['unexpected_blackouts']}"
        )
        print(summary)

        if args.out:
            out_dir = pathlib.Path(args.out)
            out_dir.mkdir(parents=True, exist_ok=True)
            (out_dir / "stress-report.json").write_text(json.dumps(stats, indent=2) + "\n")
            (out_dir / "stress-summary.txt").write_text(summary + "\n")

        if stats["underruns"] > 0 or stats["unexpected_blackouts"] > 0 or stats["state_polls"] == 0:
            return 1
        return 0
    finally:
        stop_ev.set()
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()


if __name__ == "__main__":
    sys.exit(main())
