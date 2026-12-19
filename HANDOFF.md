# Session Handoff (2026-12-17)

> **Start here:** Read `STATUS.md`, then `TASKS.md`, the only work queue, then your inbox in `comms/` (`comms/README.md`). Take the oldest `todo` row you own and set it to `doing`. When it passes its acceptance check, fill in the evidence, set it to `done`, update `STATUS.md` (now / next / blocked), then pull with rebase and push. Then take your next row without waiting to be asked.

## Current State
- **Repo:** `~/Code/lasercube-control` · Public GitHub: `https://github.com/DaveHomeAssist/lasercube-control` (`main` at `1d153e0` + Gate 2B first-light docs, zero warnings in `cargo build`, `cargo test`, and `cargo clippy --all-targets`).
  - Software fixes landed on `main` on 2026-12-17: black-samples fix (`65f99b6`, `blank_frame()` instead of an empty `Frame`), live monitor `GET /api/live` (`feba10f`), `tools/nick-pc/nick-gate.ps1` good-time gate with snooze 5/30 (`30a006c`), dimmer-stall fix where the output filter never waits on the config lock (`62f9a39`), `tools/camwatch` beam detector (`772e757`), Gate 2B docs (`9b2e72d`), and `tools/sweep/threshold_sweep.py` brightness sweep (`1d153e0`).
- **🟢 Gate 2B first light PASSED (2026-12-17 14:10 UTC).** Our own software (`lasercube-control` server on Nick's PC `DESKTOP-OAURU90`, `:8766`, USB) lit the LaserCube 1.2W Gen 1 (FW `3.7`): white test grid at 30% `14:10:02` (peak byte `77`), 50% `14:10:08` (`128`), 100% `14:10:13` (`255`), blackout `14:10:18`. Live verdict "Sending light, cube consuming", ~25 kpps, ~80% lit. Dave confirmed light ("YES", `14:10:52`). Details: `docs/verification/gate2b-12-17/NOTES.md`.
- **🟢 illixir live test PASSED (2026-12-18).** Packaged Laser Live v0.9.0-test.2 on Nick's laptop `illixir` drove the cube over USB: all nine light cues lit with the camera reading LIGHT, 0 USB drops, hard Blackout output-off in 68 ms. Open items: RGB Bars starved the ring buffer once, camera says CAMERA MOVED instead of DARK, hidden console tab trips the watchdog. Details: `docs/verification/illixir-12-18/NOTES.md`.
- **Root cause of every earlier dark run was physical, not software.** Nick's E-stop box has a **GREEN arm button (RESET) that must be pressed once, after keys ON, E-stop OUT and the white light flashing twice**. No pop-up or run asked for it, so the dark results at 13:20 (10%), 13:41 (50/75/100%), 13:45 (LaserOS handover) and 13:58 (enable-order probes) are invalid. Nick had been saying it for hours. The "Wicked Lasers restricted handshake (`0xB0`/`0xB1`)" and diode-threshold theories were red herrings; no support email was sent.
- **Pre-fire rule (every checklist, every run):** keys ON → E-stop OUT → interlock seated → **press the green RESET once, after the white light flashes twice** → then arm in software. (Earlier notes said "twice"; the engine's guidance and the 2026-12-18 illixir test confirm once.) Nick's PC session is adding this step to every pre-fire checklist in `tools/nick-pc`.
- **Lessons:** Believe Nick about his own hardware. Check the physical arming chain (keys, E-stop, green button, interlock) before any software theory.
- **Hardware verified (read-only, Gate 2A keys OFF, & Gate 2B hardware check):**
  - Model: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`LC207200086`, built `Jul-20`).
  - USB identity: `VID:PID 0x1FC9:0x04D8`, `Manufacturer: "WICKED"`, `Product: "Laserdock."`, USB serial `431FD0D000000335`, Full Speed 12 Mbit/s, all 3 interfaces vendor-specific `FF/FF/00`.
  - Live Firmware `3.7` registers (2026-12-17): `max_dac_rate = 64000`, `ringbuffer_capacity = 768`, `bulk_packet_sample_count = 64`, `0..4095` 12-bit, **`output_enabled = 1` at boot** (keys/E-stop hold emission off -> software must always send `SET_OUTPUT(0)` on connect and disarm).
  - **Gate 2A (Checklist A, keys OFF):** Passed on Nick's PC (`f6d175d`) covering connect + `0x81` read-back (`1 -> 0`), arm/stream/disarm on Test Grid, unplug while armed (no UI hang, refuses `LASER ON`, manual reconnect re-verifies `0x81 = 0`), and watchdog (~1.6 s). Needs a re-run on latest `main` before the next hardware session after Checklist B.
  - **Gate 2B (Checklist B, first light):** **🟢 First light PASSED at 14:10 UTC** with our software over USB (see top of this file). Hardware was also proven with LaserOS `0.18.6` (`11:42` and cam `12:54 UTC`) on Nick's PC (`DESKTOP-OAURU90`; RustDesk installed as a Windows service with elevated session). The earlier diode-threshold hypothesis (10% = green byte `26/255`) is retired: the dark runs were the unpressed green arm button. Whether 10% is visible is now an open measurement for the brightness sweep, not a known failure. E-stop with light on and the rest of Checklist B are still to run. Steady green glare on the wall cam (`11:42` to `11:58 UTC`) is non-beam light (likely an LED at the lens). See `docs/verification/gate2b-12-17/NOTES.md`.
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

## In Progress & Next Steps (2026-12-17, after first light)
- **In progress:**
  - Brightness sweep down to 10% with `tools/sweep/threshold_sweep.py` on Nick's PC (green button pressed first).
  - Antigravity is building LaserOS-style **Color Balance** (per-channel min/max/gamma, branch `feat/color-balance`); defaults must stay byte-identical to current output. A first cut landed on `main` as `8d9c86a` at 14:14 UTC; not yet checked on hardware.
  - Nick's PC session is adding the green-button step to every pre-fire checklist in `tools/nick-pc`.
- **Next:** Test the E-stop with light on, then finish Gate 2 Checklist B; re-run Checklist A on latest `main`.
- **Recommended improvements:**
  - SSH over Tailscale to Nick's PC (key auth, with a tunnel so the localhost-only USB rule still holds).
  - A fixed camera aimed at a target in the beam path, with the `camwatch` verdict fed into `GET /api/live`.
  - A `STATUS.md` / `TASKS.md` in this repo so agents stop stalling on unclear state.
  - Antigravity auto-allow for `git` / `cargo` (Dave's setting to change).
  - Always include the green button in pre-fire steps.

## Open Decisions & Remaining Items
- **Open decisions (Dave's calls, do not implement without approval):**
  - **P1 (decided 2026-12-17, T21):** No runtime brightness ceiling; Dave approved all levels. The master dimmer clamps every channel (D2, T193).
  - **P2 (decided 2026-12-18):** Burn speed floor 0.02 units/s hard, SLOW warning below 0.05, Burn-only point rate so requested speeds are honoured (T22; hardware rate check T192).
  - **P2:** Identify the unknown process probing port `8766` on Nick's PC.
- **Remaining v1 UI polish:** Editable keep-out mask rectangles + scale/offset UI controls (API/filter support is already wired and tested).
- **v1.5 / v2.0 (see `ROADMAP.md` and `TASKS.md`):** audio input (`src/audio.rs`), Art-Net/sACN DMX (`src/dmx.rs`), MIDI and timecode are on main behind flags, and the v1.5 simulator gate passed at `2f117a3`. Still open: raster engraving (T148) and the extra v2.0 DACs (Helios T126, WiFi LaserCube T130, IDN T137, Ether Dream T158).
