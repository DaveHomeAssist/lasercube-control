#!/usr/bin/env python3
"""
v1.5 exit-gate simulator stress harness (T116).

Drives all three real v1.5 input paths concurrently against `lasercube-control serve`
in simulator mode at 25 kpps:
  1. Synthetic 140 BPM audio (`--audio --audio-device synthetic:140`) through T110 DSP
  2. Art-Net 4 DMX at 44 Hz (`--dmx artnet`) through T102 receiver
  3. Real MIDI CC 7 + 140 BPM clock (`stress-midi` virtual port -> `--midi-port`) through T103 midir

Server stdout/stderr is drained to a log file (never an unread pipe).
Reports frame-build overruns, poll errors, `/api/live` buffer telemetry, and
every safety event separately. Never enables USB output (`--allow-usb` is never passed).
"""

import argparse
import json
import math
import pathlib
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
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
    ap.add_argument("--out", default="", help="Optional output directory for server.log and stress-report.json")
    args = ap.parse_args()

    duration_s = args.seconds if args.seconds is not None else args.minutes * 60.0
    if duration_s <= 0:
        print("ERROR: duration must be > 0", file=sys.stderr)
        return 2

    bin_path = pathlib.Path(args.bin)
    if not bin_path.exists():
        print(f"ERROR: binary not found at {bin_path} (build with cargo build first)", file=sys.stderr)
        return 2

    midi_port_name = "LaserCube Stress MIDI"
    out_dir = pathlib.Path(args.out) if args.out else pathlib.Path(tempfile.mkdtemp(prefix="lasercube-stress-"))
    out_dir.mkdir(parents=True, exist_ok=True)
    server_log_path = out_dir / "server.log"
    midi_log_path = out_dir / "midi-sender.log"

    # 1. Start virtual MIDI output sender (macOS/Linux CoreMIDI/ALSA) so --midi-port matches a real port.
    midi_log_file = open(midi_log_path, "w", encoding="utf-8")
    midi_proc = subprocess.Popen(
        [str(bin_path), "stress-midi", "--port-name", midi_port_name, "--seconds", str(int(duration_s) + 20)],
        stdout=midi_log_file,
        stderr=subprocess.STDOUT,
    )
    time.sleep(0.3)

    # 2. Start simulator with real synthetic:140 audio, Art-Net DMX, and midir MIDI listener.
    #    Drain stdout/stderr directly to server.log so the pipe can never fill on a 30-min run.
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
        "--audio",
        "--audio-device", "synthetic:140",
        "--midi-port", midi_port_name,
    ]
    print(f"[stress] starting simulator (log: {server_log_path}): {' '.join(cmd)}")
    server_log_file = open(server_log_path, "w", encoding="utf-8")
    proc = subprocess.Popen(cmd, stdout=server_log_file, stderr=subprocess.STDOUT)

    stop_ev = threading.Event()
    stats = {
        "duration_target_s": duration_s,
        "server_log": str(server_log_path),
        "artnet_packets": 0,
        "heartbeats": 0,
        "state_polls": 0,
        "frame_build_us_max": 0,
        "frame_build_budget_us": 16000,
        "frame_build_overruns": 0,
        "poll_errors": 0,
        "live_faults": 0,
        "ring_free_min": None,
        "ring_capacity": None,
        "unexpected_blackouts": 0,
        "dmx_signal_seen": False,
        "midi_enabled": False,
        "midi_signal_seen": False,
        "audio_enabled": False,
        "audio_onsets_final": 0,
        "audio_bpm_final": None,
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

        # Load a show with a CC 7 -> Gain MIDI mapping so real midir CC messages drive midi_gain.
        show = http_get_json(base, "/api/show", timeout=2.0)
        show["pps"] = 25000
        show["midi_mappings"] = [
            {
                "port_name": midi_port_name,
                "channel": 0,
                "kind": "cc",
                "number": 7,
                "target": {"kind": "gain"},
                "mode": "absolute",
            }
        ]
        http_post_json(base, "/api/show", show)

        # Arm simulator (ARM -> LASER ON) at 25 kpps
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

        threads = [
            threading.Thread(target=heartbeat_loop, daemon=True),
            threading.Thread(target=artnet_loop, daemon=True),
        ]
        for th in threads:
            th.start()

        # Main monitoring loop: poll /api/state, /api/live, and /api/events every 1 s
        start_t = time.monotonic()
        last_rev = 0
        while (time.monotonic() - start_t) < duration_s:
            try:
                st = http_get_json(base, "/api/state", timeout=2.0)
                live = http_get_json(base, "/api/live", timeout=2.0)
                stats["state_polls"] += 1

                fb = st.get("frame_build_us", {})
                fb_last = int(fb.get("last", 0))
                fb_max = int(fb.get("max", 0))
                budget = int(fb.get("budget", 16000))
                stats["frame_build_budget_us"] = budget
                if fb_max > stats["frame_build_us_max"]:
                    stats["frame_build_us_max"] = fb_max
                if fb_last > budget:
                    stats["frame_build_overruns"] += 1

                if st.get("output_state") != "laser_on":
                    stats["unexpected_blackouts"] += 1

                # Buffer telemetry from /api/live
                if live.get("fault") is True or live.get("ring_draining") is False:
                    stats["live_faults"] += 1
                rf = live.get("ring_free")
                if rf is not None:
                    stats["ring_free_min"] = rf if stats["ring_free_min"] is None else min(stats["ring_free_min"], rf)
                if live.get("ring_capacity") is not None:
                    stats["ring_capacity"] = live.get("ring_capacity")

                # Verify real inputs from /api/state.inputs
                inp = st.get("inputs", {})
                dmx_in = inp.get("dmx", {})
                midi_in = inp.get("midi", {})
                aud_in = inp.get("audio", {})
                if dmx_in.get("signal_age_ms") is not None:
                    stats["dmx_signal_seen"] = True
                if midi_in.get("enabled"):
                    stats["midi_enabled"] = True
                if midi_in.get("signal_age_ms") is not None:
                    stats["midi_signal_seen"] = True
                if aud_in.get("enabled"):
                    stats["audio_enabled"] = True
                stats["audio_onsets_final"] = int(aud_in.get("onsets", 0))
                if aud_in.get("bpm") is not None:
                    stats["audio_bpm_final"] = aud_in.get("bpm")

                ev_resp = http_get_json(base, f"/api/events?since={last_rev}", timeout=2.0)
                for ev in ev_resp.get("events", []):
                    last_rev = max(last_rev, int(ev.get("rev", last_rev)))
                    if ev.get("kind") in ("blackout", "disarm", "security", "usb", "state"):
                        stats["safety_events"].append(ev)
            except Exception as e:
                stats["poll_errors"] += 1
                print(f"[stress] poll error: {e}", file=sys.stderr)
            time.sleep(min(1.0, max(0.05, duration_s - (time.monotonic() - start_t))))

        stop_ev.set()
        for th in threads:
            th.join(timeout=2.0)

        # Clean full stop (DISARM, T235) at end of run
        try:
            http_post_json(base, "/api/disarm", {}, timeout=2.0)
        except Exception:
            pass

        stats["elapsed_s"] = round(time.monotonic() - start_t, 2)
        summary = (
            f"[stress] DONE in {stats['elapsed_s']}s | "
            f"artnet={stats['artnet_packets']} (seen={stats['dmx_signal_seen']}) | "
            f"audio_onsets={stats['audio_onsets_final']} bpm={stats['audio_bpm_final']} | "
            f"midi_enabled={stats['midi_enabled']} midi_seen={stats['midi_signal_seen']} | "
            f"frame_build_max={stats['frame_build_us_max']}us/{stats['frame_build_budget_us']}us "
            f"overruns={stats['frame_build_overruns']} poll_errors={stats['poll_errors']} "
            f"live_faults={stats['live_faults']} unexpected_blackouts={stats['unexpected_blackouts']}"
        )
        print(summary)

        (out_dir / "stress-report.json").write_text(json.dumps(stats, indent=2) + "\n")
        (out_dir / "stress-summary.txt").write_text(summary + "\n")

        failed = (
            stats["frame_build_overruns"] > 0
            or stats["poll_errors"] > 0
            or stats["live_faults"] > 0
            or stats["unexpected_blackouts"] > 0
            or stats["state_polls"] == 0
            or not stats["audio_enabled"]
            or stats["audio_onsets_final"] == 0
            or not stats["dmx_signal_seen"]
        )
        return 1 if failed else 0
    finally:
        stop_ev.set()
        for p in (proc, midi_proc):
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
        server_log_file.close()
        midi_log_file.close()


if __name__ == "__main__":
    sys.exit(main())
