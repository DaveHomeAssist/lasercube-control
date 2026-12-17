# threshold_sweep.py

Steps the `lasercube-control` server through a list of brightness caps via its HTTP API, holds each step while keeping the 1.5 s heartbeat watchdog alive (`POST /api/heartbeat` every `0.3 s`), samples `GET /api/live` every `0.5 s`, optionally checks a webcam via `../camwatch/camwatch.py --once`, and writes a CSV report.

- **Python 3 stdlib only** (no third-party packages).
- **Safety:** Always sends `POST /api/blackout` in a `finally` block and on `SIGINT` / `SIGTERM` or any error. Treat live hardware runs as Class 4 laser operation (OD4+ eyewear for 445/520/635 nm, hand on E-stop, matte wall).
- **Headers:** Every request includes `Host: 127.0.0.1:PORT`, `Origin: http://127.0.0.1:PORT`, and `Content-Type: application/json`.

## Arguments

| Flag | Default | Meaning |
|---|---|---|
| `--base URL` | *(none)* | Server base URL (for example `http://127.0.0.1:8766`) |
| `--port PORT` | `8766` | Server HTTP port (overrides port in `--base` if both are passed) |
| `--steps LIST` | `0.25,0.35,0.45,0.55,0.65,0.75,0.85,1.0` | Comma-separated brightness caps in `0.0..=1.0` |
| `--hold SEC` | `3.0` | Seconds to hold each brightness step |
| `--pattern NAME` | `test_grid` (or `clip` with `--colour`) | Show pattern (`test_grid`, `circle`, `rgb_bars`, `clip`, etc.) |
| `--colour green\|white` | *(none)* | Uploads a solid `#00ff00` or `#ffffff` SVG clip via `POST /api/clip` and selects `pattern=clip` |
| `--out FILE` | `threshold_sweep.csv` | Output CSV path |
| `--cam URL` | *(none)* | Optional webcam URL; runs `../camwatch/camwatch.py --once --json --url URL` after each step while keeping heartbeats alive |

## CSV Columns

`step, brightness, pattern, colour, peak_r, peak_g, peak_b, lit_fraction, verdict, cam_verdict, cam_exit_code, live_samples, output_state`

## Local Simulator Example (macOS / Linux)

Start the simulator (no `--allow-usb`):

```sh
cargo run -- serve --port 8799 --osc-port 29799
```

In another terminal, run the sweep:

```sh
python3 tools/sweep/threshold_sweep.py \
  --port 8799 \
  --steps 0.10,0.25,0.50 \
  --hold 2 \
  --colour green \
  --out /tmp/sim_sweep.csv
```

## Windows Example for Nick's PC (`127.0.0.1:8766`)

Assuming `lasercube-control.exe serve --allow-usb --port 8766` is running on Nick's PC with eyewear on, keys ON, and E-stop within reach:

```powershell
cd C:\Users\nickt\Code\lasercube-control
python tools\sweep\threshold_sweep.py `
  --base http://127.0.0.1:8766 `
  --steps 0.25,0.35,0.50,0.65,0.80,1.0 `
  --hold 3 `
  --colour green `
  --out C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\threshold_sweep_green.csv
```

With optional webcam verdict via `tools/camwatch/camwatch.py`:

```powershell
python tools\sweep\threshold_sweep.py `
  --base http://127.0.0.1:8766 `
  --steps 0.25,0.35,0.50,0.75,1.0 `
  --hold 3 `
  --colour green `
  --cam http://127.0.0.1:8770/stream `
  --out C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\threshold_sweep_green_cam.csv
```
