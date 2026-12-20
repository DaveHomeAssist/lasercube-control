# Product Roadmap: lasercube-control

Last updated: 2026-12-20
Baseline commit: `f74fb2e` (`main`)
Visual view: [docs/roadmap/index.html](docs/roadmap/index.html)
Format: every item carries an explicit status marker and every claimed event links its evidence. Rules and markers: [tools/roadmap/SKILL.md](tools/roadmap/SKILL.md). After editing, run `python3 -I tools/roadmap/scripts/embed.py`.

---

## 1. Product Vision & Positioning

Build a **safety-first, cross-platform Class 4 laser show and engraving controller** that starts with the LaserCube 1.2W (Gen 1 USB) and scales cleanly to multi-projector live production rigs.

### Facts
- Wicked Lasers / X-Laser LaserCube 1.2W
- Gen 1 USB
- Firmware `3.7`
- ~25 kpps

### Where lasercube-control wins over LaserOS
- **Deterministic wired USB engine** — lean Rust backend (`laser-dac` + vendored `libusb 1.0.27`) with zero Wi-Fi dropouts in crowded clubs and no cloud or account lock-in.
- **Guided, auditable safety walkthroughs** — the key/interlock/E-stop startup sequence becomes a guided operator console (`--prompter window`) with live state banners, fail-safe blackout and verification logs.
- **25 kpps point-budget optimization** — path sorting, adaptive corner dwell, blanking-shift compensation and live flicker warnings for the #1 bottleneck of 25 kpps galvos.
- **Separately gated precision engraving** — vector/raster etching (dropped in newer official LaserOS builds) behind mandatory low-power framing, diode selection, cooldowns and a stall guard.

---

## 2. Release 0.9: Hardware Qualification & v1 Core Freeze
status: 🚧
goal: Prove safe real-world emission, every hardware/software kill path, and full simulator parity before any live show or burn work.

Pre-fire rule: every checklist runs keys ON → E-stop OUT → white light flashes twice → green RESET once, before arming. Without a camera the UI asks for this check at ARM.

### Shipped on main [log]
- [🔀] **Safety & USB core** — explicit `SET_OUTPUT(0)` + `0x81` read-back on connect and disarm, read-only `probe-info`, 1.5 s watchdog, localhost/CSRF checks. `src/usb_output.rs` `src/safety.rs` `src/probe.rs` `f74fb2e`
- [🔀] **Show Mode** — Cue Pad Grid, `.ild`/`.svg` clip player and 25 kpps geometric generator. `src/cues.rs` `src/clip.rs` `src/ilda.rs` `src/patterns.rs` `f74fb2e`
- [🔀] **Burn Mode** — mandatory low-power framing, constant-velocity SVG planner, multi-pass + cooldown, diode selector, stall guard. `src/burn.rs` `src/svg_path.rs` `f74fb2e`
- [🔀] **External control & telemetry** — OSC receiver + Companion feedback, session event log with Export, simulator-only `--allow-host`. `src/osc.rs` `src/osc_feedback.rs` `src/events.rs` `src/server.rs` `f74fb2e`
- [🔀] **Operator walkthrough runner** — step-file runner, CDJ-style `--prompter window` console and non-blocking SFX cues. `src/walkthrough/mod.rs` `tools/walkthrough/` `f74fb2e`

### Hardware qualification
- **Gate 2B: first light on the cube**
  - [✅] First light from our server: white grid at 30%, 50% and 100%, Dave confirmed (2026-12-17 14:10 UTC). [Gate 2B notes](docs/verification/gate2b-12-17/NOTES.md)
  - [✅] Root cause of the dark runs found: the US E-stop box latches until green RESET is pressed. [Research](docs/research/dark-output-and-estop-latch.md)
  - [🔵] E-stop test with the beam lit
  - [🔵] Remaining Checklist B steps
  - [🔵] Brightness sweep down to 10% with `tools/sweep/threshold_sweep.py`
- [🔵] **Re-run Checklist A** on latest `main`
- [🔵] **Switch Nick's PC to the reusable walkthrough runner**
- [🔵] **Rebuild the 8765 simulator** with `--allow-host`

### Color balance
- **Per-channel min/max/gamma** — LaserOS-style, defaults byte-identical to current output. `feat/color-balance`
  - [🔀] First cut on main `8d9c86a`
  - [🔵] Hardware check on the cube

### Tooling
- [🔵] **SSH over Tailscale to Nick's PC** — key auth; the tunnel keeps the localhost-only USB rule.
- [🔵] **Fixed camera on a beam-path target** — `camwatch` verdict in `/api/live`.
- [🔵] **Repo STATUS.md and TASKS.md** as the shared work queue

### Decisions
- [✅] **P1 brightness ceiling** — no hard runtime ceiling; the master dimmer caps every channel (T21, D2, T193). [Options](docs/decisions/P1-P2-options.md)
- [✅] **P2 burn speed floor** — 0.02 units/s hard floor, SLOW warning below 0.05, Burn-only point rate (T22). [Options](docs/decisions/P1-P2-options.md)
- [🔵] **P2 unknown process probing port 8766** on Nick's PC

### Simulator acceptance
- **Gate 3 simulator acceptance**
  - [✅] Passed 2026-12-17: 92/92 Rust tests, 26/26 UI checks, 14/14 walkthrough window checks, 0 warnings. [Evidence](docs/verification/gate3-rerun-12-17/)
  - [🔵] Re-run after `fix/black-samples` lands

### Exit gate
- [🔵] E-stop test passes with the beam lit on the cube
- [🔵] Brightness sweep down to 10% passes on camera
- [🔵] Checklist A re-run passes on latest `main`
- [🔵] Gate 3 re-run passes on latest `main` with 0 warnings

---

## 3. Release 1.0: Calibrated, Field-Ready Show Controller
status: 🔵
tag: First shippable product
goal: Zero-CLI, optically calibrated, repeatable live show operation on macOS and Windows for solo operators and venues.

### Galvo & optical calibration
- [🔵] **ILDA test pattern** — circle-in-square linearity and corner check, plus a corner-pin/keystone, scale, offset and X/Y flip wizard.
- [🔵] **Per-diode color calibration** — R/G/B max-power trim, threshold and gamma so white stays neutral across the ~200/300/700 mW diodes.
- [🔵] **25 kpps path optimizer** — blanking shift, RGB color-shift timing, adaptive corner dwell, nearest-neighbor sorting, live FPS/flicker warnings.

### Show files & venue profiles
- [🔵] **Portable `.lcc` project files** — cues, safety zones, keep-out masks, horizon floor, brightness ceiling and calibration per room or venue.

### Operator safety & pre-show flow
- [🔵] **Built-in walkthrough profiles** — `solo` (4 checks) and `venue` (6 checks) in `--prompter window`, with `REMAIN` ETA and exportable safety receipts.
- [🔵] **Show-mode static-beam guard** — blanks automatically if a Show frame stalls on one coordinate.

### Packaged app & control ecosystem
- [🔵] **Signed packaged apps** — macOS `.app`/DMG and Windows `.exe`/portable bundle from reproducible CI, no Rust toolchain needed.
- [🔵] **Control templates** — Companion profile (Stream Deck XL) and QLab/Millumin OSC pack; OSC never arms and never exceeds the ceiling.

### Exit gate
- [🔵] Packaged app passes acceptance on macOS and Windows
- [🔵] Calibrated wall test with the ILDA pattern passes
- [🔵] Live hardware show rehearsal passes
- [🔵] USB disconnect and recovery verified under load

---

## 4. Release 1.5: Precision Burn Studio, DJ Audio-Reactive & DMX/MIDI
status: 🔵
goal: Expand from live cue playback into a studio vector/raster engraver and a club/DJ performance instrument.

### Burn / engraving studio
- [🔵] **Material recipe library** — wood, leather, dark acrylic, anodized aluminum with tested speed, passes, cooldown, timing and diode mode.
- [🔵] **Raster and hatch-fill planner** beyond pure SVG vector outlines
- [🔵] **Job HUD** — estimated duration, pass/cooldown timers, safe pause/resume with a mandatory low-power re-frame.

### DJ audio-reactive engine
- [🔵] **Low-latency audio input** — mic, loopback or virtual cable with BPM detection, sub-bass triggers and band modulation into safe 25 kpps scenes.
- [🔵] **Tempo sync** — tap tempo, Ableton Link and MIDI clock for 140 BPM set locking.

### Pro lighting & DJ control protocols
- [🔵] **Art-Net / sACN fixture mode** — compact 16-channel profile for Eos, GrandMA, Onyx and SoundSwitch.
- [🔵] **MIDI learn** for Launchpad, APC and DJ controllers

### Soft-dim safety layer
- [🔵] **Beam attenuation zones** — attenuate power near cameras or props while hard keep-out masks still protect eyes and reflective surfaces.

### Exit gate
- [🔵] Physical burn calibration test passes with an external focusing lens, OD4+ eyewear for 445/520/635 nm, fume extraction and a controlled enclosure
- [🔵] 30-minute audio-reactive and Art-Net stress test at 25 kpps passes with zero buffer underruns

---

## 5. Release 2.0: Multi-Unit, Network DACs & Touring Production Rig
status: 🔵
goal: Scale from a single USB LaserCube to synchronized multi-projector theatrical and touring setups.

### Multi-DAC hardware abstraction
- [🔵] **Multiple projectors at once** — extra USB LaserCubes, WiFiCube MK2 (UDP) and ILDA network DACs (EtherDream, Helios, ShowNET).
- [🔵] **Unified global E-stop and blackout plane** across all connected DACs

### Multi-zone stage canvas & timeline
- [🔵] **Stage preview** — 2D/3D with per-projector scan zones, audience-scanning hard lockouts and cross-projector cue routing.
- [🔵] **Timecode cue stacks** — LTC / MTC / OSC sync with crossfades, effect layers and live busking pages.

### Remote monitoring
- [🔵] **Live camera tile** — webcam / MJPEG / WebRTC in the operator console to check alignment and blanking remotely.

### Exit gate
- [🔵] Multi-unit synchronized show rehearsal passes
- [🔵] Fault isolation verified: one dropped DAC never stalls or unblanks another

---

## 6. Non-Negotiable Product Pillars (Every Release)

1. **Immutable Safety Core** — `SET_OUTPUT(0)` + `0x81` read-back on connect and disarm, never auto-rearm, keys and E-stop supremacy, dimmer as a hard cap, watchdog fail-safe, localhost-only with `--allow-usb`.
2. **Evidence-Gated Shipping** — every release is gated by automated unit, integration and browser tests, simulator fault injection and versioned hardware verification logs.
3. **Booth-Ready UX** — viewport-locked (`100dvh`, zero page scroll), readable from 6 to 10 feet, unmistakable color and audio state feedback, no buried safety controls.
