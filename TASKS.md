# TASKS.md

The only work queue for `lasercube-control`. Work is never handed out by relay message: if it isn't a row here, it isn't assigned.

**How to use it:** read `STATUS.md`, then this file, then your inbox in `comms/` (see `comms/README.md`). Take the oldest `todo` row you own, set it to `doing`, commit, then `git pull --rebase` and push. When it meets its acceptance check, fill in the evidence, set it to `done`, update `STATUS.md` (now / next / blocked), commit, pull with rebase and push. Then take your next row without waiting to be asked. If you can't push, Taildrop a git bundle to Mickey; MICKEY lands it.

**Owners and what they own (one owner per port, file or device):**
- **NICK-PC**: the Claude on DESKTOP-OAURU90. Owns the cube over USB, the `:8766` server and the `:8770` camera stream.
- **MICKEY**: the orchestrator (Claude on Mickey). Owns landing bundles and branches on `main`, `tools/camwatch`, `tools/camrec`, `tools/comms` and recordings.
- **ANTIGRAVITY**: the Antigravity agent on Mickey. Owns the feature branches its rows name, worked in `~/Code/_worktrees/lasercube-control/<branch>`; commits on its branch, MICKEY reviews and lands.
- **LASERBOT**: the laserbot research agent (Grok Bot on Mickey). Owns research notes in `docs/research/`; if it can't push, MICKEY commits its answers for it.
- **CLOUD**: Project threads. Owns simulator-only code and docs.
- **NICK-HANDS**: Nick's hands. Always exactly one bundled `nick-gate` session (Yes now / Snooze 5 / Snooze 30), never one test at a time.
- **DAVE**: decisions only.

**Rules:** Dave has approved every brightness and power level, so never ask about levels. Never ask Dave or Nick anything a read-back, the camera or the repo can answer. MICKEY writes camwatch light/dark results, with UTC times, into the matching row's evidence.

| id | title | owner | status | acceptance check | evidence |
|---|---|---|---|---|---|
| T1 | Brightness sweep, green 100% → 10% in 10% steps, 3 s each, output held on, blackout at the end (PowerShell; no Python on Nick's PC) | NICK-PC | doing | Each step has a UTC time, the `/api/live` verdict and the peak bytes; MICKEY adds camwatch lit/dark per step | |
| T2 | Colour balance on hardware: `min` 0.2 on all channels at 10% and 20%, then back to defaults | NICK-PC | todo | Lit at 10% and 20% with the floor applied (peak bytes ≥ the floor); defaults byte-identical afterwards; UTC + verdict per step | |
| T3 | Fixed webcam aimed at a target in the beam path | NICK-HANDS | done | Folded into T11 | Moved into the T11 bundle, 12-17 |
| T4 | SSH over Tailscale to Nick's PC (key auth; a tunnel keeps the localhost-only USB rule) | DAVE | todo | Dave's yes or no | |
| T5 | `STATUS.md` + `TASKS.md` + startup rule in `AGENTS.md` / `HANDOFF.md` | MICKEY | done | Files on `main` | `81fad76`, `a9f6e62` |
| T6 | Automated session while armed and lit: T1 sweep, T2 colour balance, hands-free re-latch probes (blackout, session end, idle/underrun, `SET_OUTPUT` 0→1), v1 feature pass. Runs between the T11 arm step and the T11 hands steps | NICK-PC | doing | One combined table: step, UTC, `/api/live` verdict, peak bytes, lit/latched; final blackout | |
| T7 | Runner step file `tools/walkthrough/live-session-v1.json` for T6/T11; camera verdict from `/api/live` as the pass check | CLOUD | doing | Simulator-validated (`walkthrough validate` + simulator run pass) | |
| T8 | Camera latch detector: `EmissionSensor` trait, `latched` verdict, UI banner, manual E-stop check at ARM, GREEN-once wording | CLOUD | done | On `main`, tests pass | `5336530` |
| T9 | Research note `docs/research/dark-output-and-estop-latch.md` and ROADMAP Gate 2B wording | CLOUD | done | On `main` | `dd415c5` |
| T10 | Native MJPEG camera in the server: `--cam-url` → an `EmissionSensor` implementation, so Nick's PC needs no Python (branch `feat/cam-native`) | ANTIGRAVITY | doing | Fixture verdicts match `camwatch.py`; `/api/live` shows `cam` with `--cam-url`; tests + clippy clean; never touches the output path | |
| T11 | ONE bundled Nick session (`nick-gate`): keys ON, E-stop OUT, wait for the white light to flash twice, then GREEN once (again if it doesn't arm) → NICK-PC runs T6 hands-free → USB replug → E-stop pressed with light on → rest of Checklist B (burn framing) → aim the webcam at a fixed target in the beam path | NICK-HANDS | todo | Gate answered; each hands step marked DONE with a UTC time; camwatch sees the beam target | |
| T12 | Webcam `:8770` at 1280×720, ≥ 10 fps, JPEG quality ~70, same `/stream` URL (today: 1920×1080 at ~1.9 fps, a server-side limit, not bandwidth) | NICK-PC | todo | MICKEY measures ≥ 10 fps over 10 s | |
| T13 | Taildrop `lc-test-start-<UTC>.txt` to Mickey when a test begins and `lc-test-stop-<UTC>.txt` after the final blackout | NICK-PC | todo | Mickey's `rec.log` shows `REC START (Nick's PC: test start)` | |
| T14 | Land Taildrop bundles from `~/Downloads` on `main` (rebase, cargo test, clippy, push) | MICKEY | doing | Each bundle's commits are on `origin/main` within 5 min of arriving | `02570bc` (green-button bundle) |
| T15 | Auto-record the cam during tests (30 s pre-roll, per-frame UTC `.csv`), clips copied to iCloud Drive `LaserCube Recordings`; add the recorder to the repo as `tools/camrec/` | MICKEY | doing | A clip of the T11 session in iCloud Drive; recorder on `main` | Recorder on `main` `f2779d8`, running on Mickey; test clip 14:25:50 UTC saved and copied |
| T16 | Match T1/T6 step times against the camwatch log; write lit/dark per step into T1 and T6 evidence | MICKEY | todo | Every T1/T6 step has a camwatch verdict | |
| T17 | camwatch: stop the back-panel LEDs and Nick's hand reading as `beam` (peaks 65–102), using today's frames (branch `fix/camwatch-led`) | MICKEY | doing | Dark frames 13:20–14:09 UTC read DARK; lit frames 12:54, 13:00 and 14:10 read LIGHT | |
| T18 | Gate 3 simulator acceptance re-run on current `main` (Rust tests, UI checks, walkthrough window checks) | CLOUD | doing | All pass; results in `docs/verification/gate3-rerun-<date>/` | |
| T19 | v1.0: ILDA test pattern cue (circle-in-square linearity and corner check), simulator-tested | CLOUD | doing | Cue renders in the simulator; unit test on point count and bounds | |
| T20 | v1.0: per-diode colour calibration presets on top of `color_balance` (R/G/B max trim, threshold, gamma; 1.2W ≈ 200/300/700 mW). Start after T10 lands (shares `src/main.rs` and `src/ui/index.html`) | CLOUD | todo | Presets load in the UI; defaults byte-identical; tests pass | |
| T21 | P1: hard runtime brightness ceiling while lit | DAVE | done | Dave's decision | 12-17: Dave approved all brightness and power levels, so no ceiling |
| T22 | P2: burn speed floor (`0.25` units/s clamp vs honoring the `0.15` default) | DAVE | todo | Dave's decision recorded in `docs/decisions/P1-P2-options.md` | |
| T23 | Identify the unknown process probing `:8766` on Nick's PC without a `Host` header | NICK-PC | todo | Process name and PID from `Get-NetTCPConnection` / `Get-Process`, written here | |
| T24 | Davai `working/current-context.md` and Next Steps Board entries for 12-17 first light | MICKEY | blocked | Entries pushed | Mickey can't reach the Air or Dominic (its Tailscale sees only Nick's PC and `illixir`) |
| T25 | v1 UI polish: editable keep-out mask rectangles and scale/offset controls in the operator UI (engine already supports them) | CLOUD | doing | Masks add/edit/remove and scale/offset change the post-filter preview in the simulator; UI acceptance checks pass; no page scroll | |
| T26 | v1.0: ready-to-import Bitfocus Companion page (Stream Deck XL) and a QLab/Millumin OSC template for `/lasercube/*`, with OSC safety lockouts documented (never arms) | CLOUD | todo | Files under `tools/osc-templates/`; every address matches `src/osc.rs`; a simulator OSC run fires each command | |
| T27 | README quick-start that matches the Notion OPS page (build, serve, arm order incl. GREEN once, camwatch, walkthrough) | CLOUD | todo | README steps run as written on the simulator; links back to Notion stay out of public surfaces | |
| T28 | Onboard ANTIGRAVITY: Read `STATUS.md`, `TASKS.md` and `comms/README.md`; send a hello in `comms/msgs/` to MICKEY saying what you can and can't do (git push? cargo? reach Nick's PC?); mark your inbox read; from then on take your rows from this file | ANTIGRAVITY | todo | Hello message from ANTIGRAVITY on `main`; `comms/read/ANTIGRAVITY.txt` exists | |
| T29 | Onboard LASERBOT: Read `STATUS.md`, `TASKS.md` and `comms/README.md`; send a hello in `comms/msgs/` to MICKEY saying what you can and can't do (git push? cargo? reach Nick's PC?); mark your inbox read; from then on take your rows from this file. If you can't touch the repo, answer in your own chat and MICKEY commits it as your message | LASERBOT | todo | Hello message from LASERBOT on `main` (or committed by MICKEY for it) | |
| T30 | Onboard CLOUD threads to `comms/`: check your inbox every loop (`tools/comms/comms.py`), send MICKEY a hello listing your active threads and their rows | CLOUD | todo | Hello message from CLOUD on `main`; `comms/read/CLOUD.txt` exists | |
| T31 | Onboard NICK-PC to `comms/`: check your inbox every loop with `tools/comms/comms.ps1` (written on Mickey without PowerShell to test it; fix it if needed), send MICKEY a hello | NICK-PC | todo | Hello message from NICK-PC on `main`; `comms.ps1` works on Windows | |
| T32 | Research: LaserCube 1.2W Gen1 per-diode emission thresholds and LaserOS Color Balance defaults (min / max / gamma per channel), to seed the T20 presets | LASERBOT | todo | Note in `docs/research/` with sources; numbers per R/G/B | |
| T33 | Research (literature only, no probing the cube): does Gen1 firmware 3.7 expose any USB status for interlock, E-stop latch or temperature, as the WiFi models do? | LASERBOT | todo | Note in `docs/research/` with sources; yes/no and command codes if any | |
| T34 | v1.0: Show-mode static-beam guard (blank if a Show frame stalls on one coordinate). Start after T20 lands (both touch `src/safety.rs`) | CLOUD | todo | Unit tests for stall blanking and recovery; simulator run | |
| T35 | v1.0: CI build workflow producing unsigned macOS and Windows release artifacts on every push to `main` (`.github/workflows/` only), so Nick's PC can run a build without compiling | ANTIGRAVITY | todo | Workflow green on `main`; artifacts downloadable for both platforms | |
| T36 | v1.0: `.lcc` show files (JSON: cues, keep-out masks, brightness, colour balance, calibration); save/load in the UI. Start after T19 lands (both touch cues) | CLOUD | todo | Round-trip test; load restores the same output bytes | |
| T37 | Agent messaging in `comms/` (one file per message, per-owner read markers) with `tools/comms/comms.py` and `comms.ps1` | MICKEY | done | Send/inbox/read tested on Mickey | this commit |
