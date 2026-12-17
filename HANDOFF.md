# Session Handoff (2026-12-17)

## Current State
- **Repo:** `~/Code/lasercube-control` · Public GitHub: `https://github.com/DaveHomeAssist/lasercube-control` (`main` at `cb94a31`, 18/18 tests passing, zero warnings).
  - Note: `cb94a31` is cleanly rebased over `c09760c` (Host/Origin/JSON CSRF hardening in `src/server.rs` and engine-synced controls in `src/ui/index.html`).
  - `HANDOFF.md` and `AGENTS.md` are local working-tree additions ready to be committed in the next session.
- **Hardware verified (read-only, keys OFF / E-stop engaged):**
  - Model: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`LC207200086`, built `Jul-20`).
  - USB identity: `VID:PID 0x1FC9:0x04D8`, `Manufacturer: "WICKED"`, `Product: "Laserdock."`, USB serial `431FD0D000000335`, Full Speed 12 Mbit/s, all 3 interfaces vendor-specific `FF/FF/00`.
  - Live Firmware `3.7` registers (2026-12-17): `max_dac_rate = 64000`, `ringbuffer_capacity = 768`, `bulk_packet_sample_count = 64`, `0..4095` 12-bit, **`output_enabled = 1` at boot** (keys/E-stop hold emission off -> software must always send `SET_OUTPUT(0)` on connect and disarm).
  - Unit is physically at Nick's house on Windows PC `DESKTOP-OAURU90` (reachable via Tailscale/RustDesk / Claude remote control).
- **macOS 27.2.1 note (Mickey):** Never install Homebrew `libusb 1.0.29` (known `IOUSBHostFamily` kernel panic on Apple Silicon macOS 26+). `laser-dac 0.14.2` (MIT) uses `rusb` with `features = ["vendored"]` (`libusb 1.0.27`), verified compiling and passing on Mickey.
- **Read-only probe rule:** `src/probe.rs` uses `rusb` directly on Interface 0 only (`0x01`/`0x81`). Do **not** revert it to `Stream::open()` (which claims Interface 1 Alt 1 and sends `0xC0` runner-mode packets).

## v1 Operator Feature Set (Locked)
- **Built & tested in `cb94a31`:**
  - Always-visible Safety & Output Bar (`Disarmed -> Armed -> LaserOn`, instant `BLACKOUT` on `Space`/`Esc`, dimmer, X/Y flip, keep-in + keep-out masks in `OutputFilter`, telemetry strip, 1500 ms UI heartbeat watchdog, Host/Origin/JSON CSRF hardening, engine-synced controls).
  - Live 2D post-filter vector preview canvas with keep-in/keep-out/blanked-jump overlays.
  - Show Mode: 9-pad Cue Grid (Test Grid, Circle, Horizon Fan, Tunnel, Liquid Sheet, Hex Polygon, RGB Bars, `LASER` vector text, Blank), all `<= 500` pts/frame for 25 kpps.
  - Burn / Engraving Mode (separately gated): low-power Framing Preview (`<= 5%`), Blue 445nm vs Full RGB selector, SVG constant-velocity vector resampler, hard job watchdog timer.
  - Pure-Rust `.ild` (Formats 0/1/4/5) and `.svg` parsers, plus UDP OSC receiver (`:9000`: `/lasercube/cue/<n>`, `/blackout`, `/dimmer`, `/mode`).
- **Remaining v1 polish / wiring:**
  - Wire `.ild` and numbered `.svg` sequence file upload/playback into Show Mode Cue Pads + UI file picker.
  - Wire Burn Mode multi-pass + cooldown timer progression + progress bar in UI.
  - Add editable Keep-Out mask rectangles + scale/offset sliders in UI.
  - Launch & visually verify v1 UI at `http://127.0.0.1:8765`.
- **Deferred to v1.5:** Audio-reactive mode, raster/hatch-fill engraving, multi-unit/network routing.
