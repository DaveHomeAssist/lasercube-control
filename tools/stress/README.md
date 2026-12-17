# v1.5 Simulator Stress Harness (`tools/stress/`, T116)

Drives all three real v1.5 input paths concurrently against `lasercube-control serve` in simulator mode at 25 kpps:
1. Synthetic 140 BPM audio (`--audio --audio-device synthetic:140`) through the real T110 DSP pipeline.
2. Art-Net 4 DMX at 44 Hz (`--dmx artnet`) through the real T102 receiver.
3. Real MIDI CC 7 + 140 BPM clock via `lasercube-control stress-midi` virtual port into `--midi-port` (T103 `midir`).

Server stdout and stderr are drained to `<out>/server.log` (never an unread pipe) so a 30-minute run cannot stall on log output.

## Usage

1-minute CI rehearsal:

```bash
cargo build --release
python3 tools/stress/stress_harness.py --bin target/release/lasercube-control --minutes 1
```

30-minute v1.5 exit-gate rehearsal:

```bash
cargo build --release
python3 tools/stress/stress_harness.py --bin target/release/lasercube-control --minutes 30 --out docs/verification/v1-5-stress-30m
```

## Pass Criteria

- `frame_build_overruns == 0` (`frame_build_us.last <= 16000` us budget).
- `poll_errors == 0` and `live_faults == 0` (`/api/live` buffer telemetry checked separately from frame-build overruns).
- `unexpected_blackouts == 0` (`output_state` stays `laser_on` for the entire run, then cleanly blacks out at shutdown).
- Real inputs confirmed active: `audio_onsets_final > 0`, `dmx_signal_seen == true`, and `midi_signal_seen == true` (on macOS/Linux virtual MIDI).
- Never enables USB output (`--allow-usb` is never passed).
