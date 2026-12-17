# v1.5 Simulator Stress Harness (`tools/stress/`, T116)

Drives synthetic 140 BPM audio beats, Art-Net 4 DMX at 44 Hz, and MIDI/OSC CC sweeps concurrently against `lasercube-control serve` in simulator mode at 25 kpps.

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

- Zero buffer underruns (`frame_build_us.last <= 16000` us budget).
- Zero unexpected blackouts (`output_state` stays `laser_on` for the entire run, then cleanly blacks out at shutdown).
- Every safety event (`blackout`, `security`, `usb`, `state`) is captured in `stress-report.json`.
- Never enables USB output (`--allow-usb` is never passed).
