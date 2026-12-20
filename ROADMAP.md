# Product Roadmap: lasercube-control

Last updated: 2026-12-17
Baseline commit: `f74fb2e` (`main`)
Hardware target (v1): Wicked Lasers / X-Laser LaserCube 1.2W (Gen 1 USB, Firmware `3.7`, ~25 kpps)
Visual view: [`docs/roadmap/index.html`](docs/roadmap/index.html) (reads this file; refresh its offline snapshot with `python3 -I tools/roadmap/embed.py`)

---

## 1. Product Vision & Positioning

Build a **safety-first, cross-platform Class 4 laser show and engraving controller** that starts with the LaserCube 1.2W (Gen 1 USB) and scales cleanly to multi-projector live production rigs.

### Where `lasercube-control` Wins Over Official LaserOS
- **Deterministic wired USB engine:** Lean Rust backend (`laser-dac` + vendored `libusb 1.0.27`) with zero Wi-Fi dropouts in crowded clubs and no cloud or account lock-in.
- **Guided, auditable safety walkthroughs:** Turns the strict key/interlock/E-stop startup sequence into a guided operator console (`--prompter window`) with live state banners, fail-safe blackout, and verification logs.
- **25 kpps point-budget optimization:** Built-in path sorting, adaptive corner dwell, blanking-shift compensation, and live flicker warnings solve the #1 hardware bottleneck of 25 kpps galvos.
- **Separately gated precision engraving:** Restores vector/raster etching (dropped in newer official LaserOS builds) behind mandatory low-power framing, diode selection, cooldowns, and a stall guard.

---

## 2. Release 0.9: Hardware Qualification & v1 Core Freeze *(Active)*

**Goal:** Prove safe real-world emission, every hardware/software kill path, and full simulator parity before any live show or burn work.

### Shipped on `main` (`f74fb2e`)
- **Safety & USB Core (`src/usb_output.rs`, `src/safety.rs`, `src/probe.rs`):** Explicit `SET_OUTPUT(0)` + `0x81` read-back on every connect and disarm, read-only `probe-info` on Interface 0 only, heartbeat watchdog (1.5 s fail-safe), and localhost/CSRF enforcement (`check_request()`).
- **Show Mode (`src/cues.rs`, `src/clip.rs`, `src/ilda.rs`, `src/patterns.rs`):** Cue Pad Grid, `.ild` and `.svg` clip player (stills + numbered sequences), and 25 kpps geometric generator.
- **Burn Mode (`src/burn.rs`, `src/svg_path.rs`):** Mandatory low-power framing preview before Start, constant-velocity SVG planner, multi-pass + cooldown, diode selector (445 nm Blue vs. Full RGB), and Burn-only stall guard.
- **External Control & Telemetry (`src/osc.rs`, `src/osc_feedback.rs`, `src/events.rs`, `src/server.rs`):** OSC receiver + Companion feedback, session event log with Export, and simulator-only `--allow-host` (refused with `--allow-usb`).
- **Reusable Operator Walkthrough Runner (`src/walkthrough/*`, `tools/walkthrough/`):** Step-file runner (`walkthrough run / plan / validate`), CDJ-style fullscreen console prompter (`--prompter window`), and non-blocking dubstep SFX cues.

### Remaining to Close v0.9
- **Gate 2B (First Light): 🟢 First light PASSED on `2026-12-17` at `14:10 UTC`.** Our server on Nick's PC (`:8766`, USB) lit the LaserCube 1.2W Gen 1 (FW `3.7`): white test grid at 30% (byte `77`), 50% (`128`), 100% (`255`), then blackout; live verdict "Sending light, cube consuming", ~25 kpps; Dave confirmed light. Root cause of the earlier dark runs was physical: the US E-stop box latches emission off after a power loss or interlock cycle until its **green RESET button** is pressed (manual p. 14: once, after the white light flashes twice; Nick pressed it twice), and no run asked for it. The handshake and diode-threshold theories were red herrings (see `docs/research/dark-output-and-estop-latch.md`). Fixes on `main`: `65f99b6`, `feba10f`, `30a006c`, `62f9a39`, `772e757`, `9b2e72d`, `1d153e0`. See `docs/verification/gate2b-12-17/NOTES.md`.
  - **Still open in Gate 2B:** E-stop test with light on, the rest of Checklist B, and the brightness sweep down to 10% (`tools/sweep/threshold_sweep.py`).
  - **Pre-fire rule:** every checklist includes keys ON → E-stop OUT → wait for the white light to flash twice → green RESET once, before arming (in every `tools/nick-pc` and `tools/walkthrough` step). `/api/live` reports `latched` when a camera sees no light after 3 s of lit data (`5336530`); without a camera the UI asks for the check at ARM.
- **Color Balance (in progress, Antigravity, `feat/color-balance`):** LaserOS-style per-channel min/max/gamma with defaults byte-identical to current output. First cut on `main` as `8d9c86a`; hardware check pending. Early slice of the v1.0 per-diode color calibration below.
- **Recommended tooling:** SSH over Tailscale to Nick's PC (key auth, tunnel keeps the localhost-only USB rule), fixed camera on a beam-path target with `camwatch` verdict in `/api/live`, and a repo `STATUS.md`/`TASKS.md`.
- Re-run **Checklist A** on latest `main`, switch Nick's PC to the reusable runner, and rebuild the `8765` simulator with `--allow-host`.
- Resolve open decisions (see `docs/decisions/P1-P2-options.md`):
  - **P1 (decided 2026-12-17, T21):** No hard runtime brightness ceiling; Dave approved all levels. The master dimmer is a hard cap on every channel (D2, T193).
  - **P2 (decided 2026-12-18, T22):** Burn speed floor 0.02 units/s hard, SLOW warning below 0.05, Burn-only point rate.
  - **P2:** Identify the unknown process probing port `8766` on Nick's PC.
- **Gate 3 simulator acceptance re-run:** Passed on `2026-12-17` (92/92 Rust tests, 26/26 UI checks, 14/14 walkthrough window checks, 0 warnings; see `docs/verification/gate3-rerun-12-17/`). Re-run after `fix/black-samples` lands.

---

## 3. Release 1.0: Calibrated, Field-Ready Show Controller *(First Shippable Product)*

**Goal:** Zero-CLI, optically calibrated, repeatable live show operation on macOS and Windows for solo operators and venues.

### Deliverables
- **Galvo & Optical Calibration Suite:**
  - Built-in **ILDA Test Pattern** (circle-in-square linearity and corner check) plus interactive corner-pin/keystone, scale, offset, and X/Y flip wizard.
  - **Per-diode color calibration:** R/G/B max-power trim, threshold, and gamma curves to balance the asymmetric LaserCube 1.2W diodes (~200 mW R, ~300 mW G, ~700 mW B) so white stays neutral and fades stay even.
  - **25 kpps Path Optimizer:** Tunable blanking shift (eliminates ghost streaks), RGB color-shift timing offset, adaptive corner dwell points, and nearest-neighbor path sorting with live FPS/flicker warnings.
- **Show Files & Venue Profiles:**
  - Portable `.lcc` (JSON) project files storing cues, safety zones, keep-out masks, horizon floor, brightness ceiling, and optical calibration per room or venue.
- **Operator Safety & Pre-Show Flow:**
  - Built-in `solo` (4-check) and `venue` (6-check) walkthrough profiles in `--prompter window`, with live CDJ `REMAIN` ETA timer and exportable run safety receipts.
  - **Show-Mode Static-Beam Guard:** Automatically blanks if a Show frame stalls on a single coordinate (defense-in-depth alongside hardware keys/E-stop).
- **Packaged App & Control Ecosystem:**
  - Signed macOS `.app`/DMG and Windows `.exe`/portable bundle built via reproducible CI (no Rust toolchain required).
  - Ready-to-import Bitfocus Companion profile (Stream Deck XL) and QLab/Millumin OSC template pack, with strict OSC safety lockouts (never arms, never exceeds brightness ceiling).

### Exit Gate
Packaged-app acceptance on macOS and Windows, calibrated wall test with the ILDA pattern, live hardware show rehearsal, and verified USB disconnect/recovery under load.

---

## 4. Release 1.5: Precision Burn Studio, DJ Audio-Reactive & DMX/MIDI

**Goal:** Expand from live cue playback into a studio vector/raster engraver and a club/DJ performance instrument.

### Deliverables
- **Burn / Engraving Studio:**
  - Material recipe library (wood, leather, dark acrylic, anodized aluminum) with tested linear speed, pass count, cooldown, laser-on/off timing, and diode mode (445 nm Blue kerf vs. Full RGB).
  - Raster and hatch-fill engraving planner (beyond pure SVG vector outlines).
  - Job HUD with estimated duration, pass/cooldown timers, and safe pause/resume (mandatory low-power re-frame before resuming).
- **DJ Audio-Reactive Engine:**
  - Low-latency audio input (mic / loopback / virtual audio cable) with BPM detection, sub-bass triggers, and frequency-band modulation mapped to safe 25 kpps geometric scenes.
  - Tap-tempo, Ableton Link, and MIDI clock sync for tight 140 BPM set locking.
- **Pro Lighting & DJ Control Protocols:**
  - **Art-Net / sACN DMX fixture mode** (compact 16-channel profile: Safety/Enable, Cue Select, Dimmer within ceiling, Scale/Pos, Rotation, Color, Speed) for Eos, GrandMA, Onyx, and SoundSwitch.
  - Native MIDI learn for Launchpad, APC, and DJ controllers.
- **Soft-Dim Safety Layer:**
  - **Beam Attenuation Zones** (attenuate power in sensitive regions such as cameras or stage props, while preserving hard keep-out masks for eyes and reflective surfaces).

### Exit Gate
Physical burn calibration test (external focusing lens, OD4+ eyewear for 445/520/635 nm, fume extraction, controlled enclosure) plus a sustained 30-minute audio-reactive and Art-Net stress test at 25 kpps with zero buffer underruns.

---

## 5. Release 2.0: Multi-Unit, Network DACs & Touring Production Rig

**Goal:** Scale from a single USB LaserCube to synchronized multi-projector theatrical and touring setups.

### Deliverables
- **Multi-DAC Hardware Abstraction:**
  - Simultaneous control of multiple projectors: additional USB LaserCubes, WiFiCube MK2 (UDP), and ILDA network DACs (EtherDream, Helios, ShowNET).
  - Unified global E-stop and blackout plane across all connected DACs.
- **Multi-Zone Stage Canvas & Timeline Sequencer:**
  - Unified 2D/3D stage preview with per-projector scan zones, audience-scanning hard lockouts, and cross-projector cue routing.
  - Timecode-synced (LTC / MTC / OSC) cue stacks with fade/crossfade transitions, effect layers, and live busking pages.
- **Integrated Remote Monitoring:**
  - Optional live webcam / MJPEG / WebRTC monitor tile inside the operator console to verify beam alignment and blanking remotely alongside telemetry.

### Exit Gate
Multi-unit synchronized show rehearsal plus fault-isolation verification proving that one dropped DAC never stalls or unblanks another.

---

## 6. Non-Negotiable Product Pillars (Every Release)

1. **Immutable Safety Core:** `SET_OUTPUT(0)` + `0x81` read-back on connect and disarm, never auto-rearm (USB auto-reconnect always returns DISARMED), physical keys and E-stop supremacy, master dimmer as a hard cap on every channel, watchdog fail-safe, and strict localhost-only enforcement whenever `--allow-usb` is active.
2. **Evidence-Gated Shipping:** Every release is gated by automated unit/integration/browser tests, simulator fault-injection, and versioned hardware verification logs.
3. **Booth-Ready UX:** Strictly viewport-locked (`100dvh`, zero page scroll), readable from 6 to 10 feet away, unmistakable color and audio state feedback, and zero buried safety controls.
