# AGENTS.md: LaserCube 1.2W (Gen 1 USB) Control Interface

> **Start here:** Read `STATUS.md`, then `TASKS.md`, the only claim file (its rows are also in `DB | Agent Work Queue` in Dave's Notion, the one task list for every agent, so set the row to match), then your inbox in `comms/` (`comms/README.md`). Take the oldest `todo` row you own and set it to `doing`. When it passes its acceptance check, fill in the evidence, set it to `done`, update `STATUS.md` (now / next / blocked), then pull with rebase and push. Then take your next row without waiting to be asked.

Last updated: 2026-12-20
Status: Gates 1 and 2 passed; first light with our software 2026-12-17 14:10 UTC (`docs/verification/gate2b-12-17/NOTES.md`); packaged-app live test passed 2026-12-18 on illixir (`docs/verification/illixir-12-18/NOTES.md`); hardware locked (`PAUSE.json`); new work is simulator-first

## 1. Mission & Repo
- **Goal:** Build a custom, safety-first control interface for Dave's **Wicked Lasers / X-Laser LaserCube 1.2W (Gen 1 USB)** (`S/N: LC207200086`, Mfg `Jul-20`). Build and verify v1 completely offline against the simulator on Mickey before any live hardware emission.
- **Canonical repo:** `~/Code/lasercube-control` · Public GitHub: `https://github.com/DaveHomeAssist/lasercube-control` (branch `main`). Never commit secrets, tokens, personal Gmail addresses, or hardcoded `/Users/mickey` paths (use `~` or `$HOME`).
- **Reference checkouts:** `~/Downloads/LaserCube/references/laserdocklib` (reference only) and `~/Downloads/LaserCube/references/laser-dac-rs` (backend reference). Verification dumps live in `docs/verification/`.

## 2. Target Hardware & Verified Ground Truth (2026-12-17)
- **Laser:** Class 4 RGB diode projector, 1.2 W total (~200 mW 635 nm R, ~300 mW 520 nm G, ~700 mW 445 nm B), ~4.0 mm beam, ~1.0 mRad divergence, ~25 kpps scanners @ 6°–8°.
- **I/O:** Micro-USB only (unplugging USB acts as a hardware interlock). No Wi-Fi, Ethernet, ILDA, or XLR DMX. WiFiCube MK2 UDP specs are design background only; this unit does **not** use UDP.
- **Physical unit location:** At Nick's house. Nick has two Windows computers and the cube can be plugged into either; confirm which before any hardware work. Both are on the `nononsensephl` tailnet, reachable via Tailscale / RustDesk / Claude remote control:
  - `DESKTOP-OAURU90`: desktop, `100.123.118.113`, source checkout. Gate 2A/2B and first light (2026-12-17).
  - `illixir`: Lenovo laptop, `100.110.94.100`, packaged build plus SSH (`nickt`, key only). Live test 2026-12-18 (`docs/verification/illixir-12-18/`). The cube was last on this machine.
  - Machine table and scripts: `tools/nick-pc/README.md`.
- **Verified USB & Firmware 3.7 probe (2026-12-17, keys OFF / E-stop engaged):**
  - `VID:PID 0x1FC9:0x04D8`, `Manufacturer: "WICKED"`, `Product: "Laserdock."`, USB serial `431FD0D000000335`, Full Speed 12 Mbit/s.
  - All 3 interfaces vendor-specific (`FF/FF/00`): Interface `0` Control Bulk OUT `0x01` / IN `0x81` (64 B); Interface `1` Alt `0` ISO `0x04` (512 B) / Alt `1` Data Bulk OUT `0x03` (64 B); Interface `2` Bulk `0x02`/`0x82` (unused).
  - Firmware `3.7`: `max_dac_rate = 64000`, `ringbuffer_capacity = 768` (~30.7 ms @ 25 kpps), `bulk_packet_sample_count = 64` (512 B), `min..max = 0..4095` (12-bit, X flipped by default), `sample_element_count = 4` (8 B LE: `rg: u16, b: u16, x: u16, y: u16`).
  - **CRITICAL QUIRK:** `output_enabled = 1` at boot/rest — only the physical keys and E-stop hold emission off.
  - Live emission is verified only by the two hardware sessions above (first light 2026-12-17, illixir 2026-12-18). Anything newer is simulator-verified only until a hardware session with camera evidence says otherwise; never claim live-output readiness from simulator tests.

## 3. Backend, Toolchain & Platform Rules
- **Backend:** Use **`laser-dac` (`v0.14.2`, MIT)** (`lasercube-usb` feature). Do **not** use `Wickedlasers/laserdocklib` (LGPL-3.0, archived, infinite USB timeouts, Windows-isms).
- **macOS Driver & `libusb` Rule (CRITICAL):**
  - No extra macOS USB driver is required (`libusb` claims Interfaces 0 & 1 via IOKit).
  - **Never install or link Homebrew `libusb 1.0.29`** on Apple Silicon / macOS 26+ (known `IOUSBHostFamily` kernel panic). Keep `rusb` with `features = ["vendored"]` (`libusb 1.0.27`).
- **Host Environment (Mickey):** Apple M5 Max, 36 GB RAM, macOS 27.2.1, `cargo 1.100.1`, `cmake 4.5.1` installed, Stream Deck XL attached. Keep the Rust engine lean (no async runtime bloat, pure-Rust `.ild`/`.svg`/OSC parsers).

## 4. Locked v1 Operator Feature Scope
1. **Always-Visible Safety & Output Bar**
   - Two-step `ARM` -> `LASER ON` state machine (`Disarmed` -> `Armed` -> `LaserOn`); instant `BLACKOUT` (`Space` / `Esc`); explicit `Simulator` vs. `Hardware USB` (`--allow-usb`) mode.
   - Master dimmer (0–100%, default 10%), X/Y flip, scale/offset, and Safety Zones (keep-in + keep-out masks enforced in `SafetyFilter` / `OutputFilter` before transmission).
   - Live telemetry strip: connection state, PPS, points/frame, EST FPS, ring-buffer health (768), OSC status, watchdog status.
2. **Live Vector Preview Viewport**
   - Real-time 2D canvas rendering the post-filter point stream with toggleable blanked-path and safety-zone overlays.
3. **Two Operator Modes**
   - **Show Mode:** Cue Pad Grid, `.ild` + `.svg` player (single frames + numbered sequences), and built-in geometric/beam generator (fans, tunnels, sheets, polygons, text) tuned for 25 kpps (`<= 500` pts/frame).
   - **Burn / Engraving Mode (separately gated):**
     - Mandatory low-power Framing Preview (`<= 5%` outline for alignment & lens focus).
     - Constant-velocity SVG vector path planner (configurable linear speed / PPS, multi-pass + cooldown, blanked jumps).
     - Diode selector: **Blue-only (445 nm, ~700 mW, sharpest kerf)** vs. **Full RGB (1.2 W max)**.
     - Hard job/dwell watchdog timer + instant cancel.
4. **External Control (v1)**
   - OSC UDP receiver (`:9000`: `/lasercube/cue/<n>`, `/lasercube/blackout` (laser off, stays ARMED), `/lasercube/disarm`, `/lasercube/dimmer`, `/lasercube/mode`) for Stream Deck XL (Companion), Millumin, and QLab.
5. **v1.5 and later (originally deferred from v1)**
   - Audio input, Art-Net/sACN DMX, MIDI and timecode are now on main behind flags (v1.5 simulator gate passed at `2f117a3`). Raster/hatch-fill engraving (T148) and extra v2.0 DACs (T126, T130, T137, T158) are queued in `TASKS.md`. Build them only from a `TASKS.md` row.

## 5. Non-Negotiable Safety, Security & UI Invariants
- Treat the unit as a **Class 4 laser** at all times. Physical keys, interlock, and E-stop remain mandatory; never rely on software stop alone.
- **Explicit `SET_OUTPUT(0)`:** Because Firmware `3.7` boots at `output_enabled = 1`, send `SET_OUTPUT(0)` on every USB connect and every disarm/blackout. Never auto-rearm on USB reconnect, mode switch, or error (T47 auto-reconnect is ON and always returns DISARMED).
- **Hardware lock (T195):** `PAUSE.json` is the one lockout for real light, managed only with `lasercube-control pause set|clear|status`. Missing or unreadable counts as locked; a lock on `origin/main` locks too. Never delete or hand-edit it to unlock, and never add another lock source. The simulator is never locked.
- **Strictly read-only `probe-info`:** `src/probe.rs` MUST use `rusb` directly on Interface 0 only (`0x01`/`0x81`) with read-only `GET` opcodes. Never call `Stream::open()` for read-only probing (it claims Interface 1 Alt 1 and sends `0xC0` runner-mode packets).
- **Burn Mode physical requirements:** External focusing lens for wood/leather etching, **OD4+ eyewear covering 445/520/635 nm**, fume extraction, and a controlled enclosure.
- **HTTP/UI hardening:** Preserve `check_request()` Host/Origin/JSON CSRF checks on `POST` routes (with `/api/blackout` and `/api/disarm` always exempt). Keep the web UI strictly viewport-locked (`100dvh`, zero page scroll) and engine-synced (`syncControls()` + `editSeq` + `dragging`).
- **Separate acceptance evidence required for:** (1) USB enumeration & control probe *(verified 2026-12-17)*, (2) simulator/output behavior *(in progress)*, (3) disconnect/timeout/crash fault handling, and (4) physical safety controls.

## 6. Current Open Gates & Git Delivery
- **Gate 1 (Hardware ID & FW Probe):** Complete (`2026-12-17`: `0x1FC9:0x04D8`, `431FD0D000000335`, FW `3.7`, recorded in `docs/verification/`).
- **Gate 2A (Keys-OFF Hardware Dry Run):** Passed on Nick's PC (`f6d175d`: connect + `0x81` read-back, arm/stream/disarm, unplug while armed, watchdog). Re-run Checklist A on latest `main` before the next hardware session after first light.
- **Gate 2B (First Light):** Passed 2026-12-17 14:10 UTC on Nick's PC (`DESKTOP-OAURU90`, `docs/verification/gate2b-12-17/NOTES.md`); packaged-app live test passed 2026-12-18 on `illixir` (`docs/verification/illixir-12-18/NOTES.md`). Still open: camera evidence for the E-stop with the beam lit and the rest of Checklist B (see `ROADMAP.md` release 0.9).
- **Gate 3 (Offline v1 Simulator Acceptance):** First pass 2026-12-17 (evidence in `docs/verification/gate3-rerun-12-17/`). Latest run on `314a3cf` (2026-12-20): 452 Rust tests, `cargo clippy --all-targets -- -D warnings` 0 warnings, UI acceptance 124/124, show file check 11/11. Remaining v1 UI polish: editable keep-out mask rectangles + scale/offset UI controls. P1 decided 2026-12-17 (T21): no runtime brightness ceiling. D2 decided 2026-12-18: the dimmer clamps every channel (T193). D3/T47 decided 2026-12-18: USB auto-reconnect ON, always DISARMED, flap limit 3 in 10 min. P2 burn speed floor decided 2026-12-18 (0.02 units/s hard floor, SLOW band below 0.05, Burn-only point rate; see T22). See `HANDOFF.md` and `ROADMAP.md`.
- **Operator walkthroughs:** `lasercube-control walkthrough run|plan|validate <step file>` runs the guided walkthroughs for Nick (`tools/walkthrough/`, Checklist B first light and Checklist A step 5) with `--prompter popup` (default) or `--prompter window` (CDJ console HUD). The runner owns blackout-on-No/timeout, heartbeat, status header and evidence; step files cannot loosen it. DRY RUN unless `--live --hardware`. See `tools/walkthrough/README.md`.
- **Git delivery:** No PRs, ever. Run `cargo test`, `cargo build` and `cargo clippy --all-targets` (all passing, zero warnings in each), fetch, rebase onto `origin/main` if it moved, rerun them, push `main`, and verify `git ls-remote origin main`. Never force-push `main`.
