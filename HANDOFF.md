# Session Handoff (2026-12-17)

## Current State
- **Repo:** `~/Code/lasercube-control` · Public GitHub: `https://github.com/DaveHomeAssist/lasercube-control` (`main` at `772e757` + Gate 2B notes update, zero warnings in `cargo build`, `cargo test`, and `cargo clippy --all-targets`).
  - Recent `main` additions through `772e757`: black-samples fix (`65f99b6`, `blank_frame()`), live monitor `GET /api/live` (`feba10f`), `tools/nick-pc/nick-gate.ps1` snooze pop-up (`30a006c`), dimmer-stall fix where the output filter never waits on the config lock (`62f9a39`), and `tools/camwatch` beam detector (`772e757`).
- **Hardware verified (read-only, Gate 2A keys OFF, & Gate 2B hardware check):**
  - Model: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`LC207200086`, built `Jul-20`).
  - USB identity: `VID:PID 0x1FC9:0x04D8`, `Manufacturer: "WICKED"`, `Product: "Laserdock."`, USB serial `431FD0D000000335`, Full Speed 12 Mbit/s, all 3 interfaces vendor-specific `FF/FF/00`.
  - Live Firmware `3.7` registers (2026-12-17): `max_dac_rate = 64000`, `ringbuffer_capacity = 768`, `bulk_packet_sample_count = 64`, `0..4095` 12-bit, **`output_enabled = 1` at boot** (keys/E-stop hold emission off -> software must always send `SET_OUTPUT(0)` on connect and disarm).
  - **Gate 2A (Checklist A, keys OFF):** Passed on Nick's PC (`f6d175d`) covering connect + `0x81` read-back (`1 -> 0`), arm/stream/disarm on Test Grid, unplug while armed (no UI hang, refuses `LASER ON`, manual reconnect re-verifies `0x81 = 0`), and watchdog (~1.6 s). Needs a re-run on latest `main` before the next hardware session after Checklist B.
  - **Gate 2B (Checklist B, first light):** **Hardware proven healthy** on Nick's PC (`DESKTOP-OAURU90`; RustDesk installed as a Windows service with elevated session): LaserOS `0.18.6` lased cleanly (`11:42` and cam `12:54 UTC`). Black-samples bug fixed (`65f99b6`), dimmer-stall fixed (`62f9a39`). Our software ran on `:8766` (USB) at `10%` (`~13:20 UTC`) and Nick saw no light; leading hypothesis is the **diode lasing threshold** (`10%` sends green byte `26/255`, since dimmer scales color linearly in `laser-dac`). `30%` (byte `77`) and `50%` (byte `128`) repeats were running on Nick's PC (result pending). Steady green glare on the wall cam (`11:42` to `11:58 UTC`) is non-beam light (likely an LED at the lens). See `docs/verification/gate2b-12-17/NOTES.md`.
- **macOS 27.2.1 note (Mickey):** Never install Homebrew `libusb 1.0.29` (known `IOUSBHostFamily` kernel panic on Apple Silicon macOS 26+). `laser-dac 0.14.2` (MIT) uses `rusb` with `features = ["vendored"]` (`libusb 1.0.27`), verified compiling and passing on Mickey.
- **Read-only probe rule:** `src/probe.rs` uses `rusb` directly on Interface 0 only (`0x01`/`0x81`). Do **not** revert it to `Stream::open()` (which claims Interface 1 Alt 1 and sends `0xC0` runner-mode packets).

## v1 Operator Feature Set & Verification Status
- **Built & simulator-verified (`docs/verification/gate3-rerun-12-17/`):**
  - **Safety & Output Bar:** Two-step `Disarmed -> Armed -> LaserOn`, instant `BLACKOUT` (`Space`/`Esc` from every focus, including Burn SVG textarea), dimmer, X/Y flip, keep-in + keep-out masks in `OutputFilter`, telemetry strip, 1500 ms UI heartbeat watchdog (verified 1398 ms under 385k-pt burn), Host/Origin/JSON CSRF hardening, simulator-only `--allow-host` (refused with `--allow-usb`), and engine-synced controls.
  - **Show Mode:** 9-pad Cue Grid (all `<= 500` pts/frame for 25 kpps) plus `.ild` (Formats 0/1/4/5) and `.svg` clip player (cue 10, `POST /api/clip`, stills + numbered sequences).
  - **Burn / Engraving Mode (separately gated):** Mandatory low-power Framing Preview (`<= 5%` for 2 s while `LASER ON` before Start unlocks), Blue 445 nm vs. Full RGB selector, SVG constant-velocity resampler, multi-pass + cooldown progression, Burn-only stall guard, and hard job watchdog timer.
  - **OSC & Observability:** UDP OSC receiver (`:9000`: `/lasercube/cue/<n>`, `/blackout`, `/dimmer`, `/mode`), read-only OSC status feedback for Companion (`src/osc_feedback.rs`), and session event log with Export (`src/events.rs`).
  - **Reusable Operator Walkthrough Runner (`src/walkthrough/`, `tools/walkthrough/`):** Data-driven `walkthrough run | plan | validate` with `checklist-a-step5-unplug.json` and `checklist-b-first-light.json`, `--prompter popup` and CDJ-style `--prompter window` (verified 14/14 browser checks including `Space` blackout and `RUNNER LOST` crash recovery).
  - **Product Roadmap:** Saved in `ROADMAP.md` (v0.9 through v2.0).

## Open Decisions & Remaining Items
- **Open decisions (Dave's calls, do not implement without approval):**
  - **P1 (before shows):** Hard runtime brightness ceiling while the laser is on (OSC can currently reach 100%).
  - **P2:** Burn speed floor (requests below `0.25` units/s currently run at `0.25`, affecting the `0.15` default).
  - **P2:** Identify the unknown process probing port `8766` on Nick's PC.
- **Remaining v1 UI polish:** Editable keep-out mask rectangles + scale/offset UI controls (API/filter support is already wired and tested).
- **Deferred to v1.5 / v2.0 (see `ROADMAP.md`):** Audio-reactive visualizer mode, raster/hatch-fill engraving, Art-Net/sACN DMX, multi-unit/network DAC routing.
