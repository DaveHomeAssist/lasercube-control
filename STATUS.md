Hardware unlocked: `PAUSE.json` is `"paused": false` (cleared by DAVE at 2026-12-22 05:56:57Z, `8800fa6`). Dave approved T249 on 2026-12-27 23:45 ET: one bundled T250 session, then re-lock `PAUSE.json` afterward. Check with `lasercube-control pause status`.

# STATUS.md

Read this first, then `TASKS.md` (the only work queue), then your inbox in `comms/`. History is `git log`.

**Lock rule (T195):** the hardware lock is `PAUSE.json`, managed only with `lasercube-control pause set|clear|status`. With `--allow-usb` the engine refuses ARM / LASER ON while it is locked (missing or unreadable counts as locked), and blacks out within 500 ms if a lock appears while lit. A lock pushed to main reaches a running engine on its own within about 20 to 35 s. NICK-PC: when `pause status` says HARDWARE LOCKED, stop every run and pop-up and start nothing on the cube. The old `PAUSED` first line and `PAUSED` file no longer do anything.

## Now
- 01-02: Sprint (T152, T175, T179, T186, T288, T289): LTC timecode input, webcam shift check, bow and wide angle correction, path optimizer (off by default), Admin questions settled by the engine, ILDA export faults fixed. Independent [review](docs/verification/sprint-2027-01-02/REVIEW.md). Simulator-verified only, not released, not run on the cube.
- 12-30: Video studio exports `.ild` and `.llvclip` files to a place you pick (T287): `scripts/video_acceptance.js`. Simulator-verified only; no other laser program has opened a file yet, and the save windows have not been tried by hand.
- 12-29: Effect rack (T282): knobs for the five cue effects, in a new Effects panel. `scripts/effects_acceptance.js`. Simulator-verified only.
- 12-29: Armed reminder (T280) and Rotate (T281): a timer and a note while the laser is armed but off, and a set angle for the live picture. `scripts/armed_rotate_acceptance.js`. Simulator-verified only.
- 12-28: macOS timeline flake check done (T245): six green CI runs in a row on main, and no `tests/timeline.rs` failure on macOS since the fix. Read from existing runs; no code changed.
- 12-28: Video studio no longer takes an earlier picture for one that arrives more than 2 s late (T276): `scripts/video_acceptance.js`. Simulator-verified only.
- 12-28: Watch remote step 1 (T277, L47): paired, signed listener and Setup > Inputs > Watch. iPhone and Apple Watch apps are in `remotes/apple` (T278), built and run in paired simulators on GitHub. No real watch, phone or cube tried; the speed test on Dave's watch is next.
- 12-24: Keyboard audit fixes and cue keys (T275, L46): `scripts/keys_acceptance.js`. Simulator-verified only.
- 12-23: Show timeline T237 to T239 (lands PR #12): MIDI learn and DMX channel 16 fire GO and BACK (never arm), the strip zooms and entries drag, and the internal clock sits behind the same `TimecodeSource` as MTC and OSC. Simulator-verified only.
- 12-23: SVG motion editor (T205, lands PR #13): Clips > Add > Animate an SVG, on top of the T202 to T204 engine. Simulator-verified only (`docs/verification/svg-motion-editor-12-23/`).
- 12-23: SVG motion engine (T202 to T204): `POST /api/motion` turns an SVG, its own animations and a recipe into a clip in the media library, with checks for frames the safety filter would blank. The editor screen is T205 (above). Simulator-verified only (`docs/verification/svg-motion-12-23/`).
- 12-23: Media browser, content tabs, folder and image import, built-in patterns on any pad (T257 to T259, L42). Simulator-verified only (`docs/verification/media-browser-12-23/`).
- 12-22: `v0.9.0-test.3` is published as a pre-release: tag at `c7a9ccf`, pushed on Dave's go, with unsigned Windows and macOS packages on the [release page](https://github.com/DaveHomeAssist/lasercube-control/releases/tag/v0.9.0-test.3). Like every release it is the simulator build (Laser Live never passes `--allow-usb`). `CHANGELOG.md` records it and the version fields now read `0.9.0-test.4` for the next tag. Hardware stays locked.
- 12-22: Media Library T198/T199/T201: imported clips stay in a library on disk, any pad can play one, and the Clips tab is a searchable picker. Assigning changes nothing on air until the pad fires. Simulator-verified only (`docs/verification/media-library-12-22/`). T217 is done too: the video converter keeps saved previews in a library of their own beside it. The SVG motion rows start at T202. Hardware stays locked.
- 12-21/22: PRs #8 (SVG overhaul, `fccb79a`), #9 (video clip import, `06b1336`, L34), #10 (bug reports, `4f3920a`, L33) and #11 (flight-recorder fixes, Windows CPU/RSS, CI flake fixes, `b4241f1`) landed; CI now also runs show file, timeline and report acceptance. T234: versions read `0.9.0-test.3` and the release workflow refuses a mismatched tag. Simulator-verified only; hardware stays locked.
- 12-21: Video clip import T244 (`.llvclip` export from `tools/video_sim/`, Clip Player import in Laser Live). Simulator-verified only. Spec `docs/specs/video-clip-import-v1.md`. Hardware stays locked.
- 12-20: Console restyle from the mockups (`367c79b`, mapping `docs/specs/console-mockup-mapping.md`), Last session panel (T73, `6e36ccf`), roadmap builder with validator and rendered page (`dfb05b1`, `0b07031` PR #7), Media Picker and SVG Motion spec v2 with Dave's M1-M4 decisions (`e89720d`, `9e30a4e`). SVG import overhaul T196/T197/T200 is open as PR #8 (CI green, not merged). Simulator-verified only.
- 12-20 audit of main: 452 Rust tests, clippy 0, UI acceptance 124/124 on `314a3cf` (report in the project files, not the repo).
- 12-18: illixir live test PASSED: packaged Laser Live `v0.9.0-test.2` on Nick's laptop lit all nine light cues, camera read LIGHT, hard Blackout output off in 68 ms, 0 USB drops (`docs/verification/illixir-12-18/NOTES.md`). Its open findings are queued as new TASKS rows.
- Video simulator tasks T210 through T223. [Standalone simulator](tools/video_sim/README.md) and [evidence](docs/verification/video-sim-v1.md). Real Resolume and runtime qualification, target-platform timing and shared media dependencies remain open. No output or safety changes.
- 12-18: Live monitor thermal advisories (T171) and USB auto-reconnect opt-out flag/UI toggle (T156) landed (simulator-verified only).
- 12-18: Helios USB DAC behind `DacOutput` landed (T126; fake-transport verified only; off unless `--multi-dac --allow-usb` finds a Helios).
- 12-18: Burn stall guard sharp-corner and narrow-outline fix landed (T142; simulator-verified only).
- 12-18: Dave decided T47/D3: USB auto-reconnect is ON (always DISARMED, never SET_OUTPUT(1), flap limit 3 in 10 min). Simulator-verified only.
- 12-18: T195 made the hardware lock (`PAUSE.json`) the one deliberate lockout for every path: fail-safe (missing/corrupt = locked), fixed lock folder, origin/main locks, 250 ms poll (measured worst 245 ms to blackout). Locked since 12-17 19:22 UTC; nothing runs on the cube until Dave clears it.
- First light 14:10 UTC; our software lit the cube down to 10% on cam. Arming: keys ON, E-stop OUT, white light flashes twice, GREEN once (again if it doesn't arm).
- Landed since: two-stage blackout with hard cut (T133), effect layers (T131), hot-spot guard (T139), CI de-flake (T141, CI green), multi-DAC fault isolation (T147), bounded USB data writes + `usb_drops` telemetry via vendored laser-dac (T159, `ecff2ee`), opt-in `serve --supervised` that kills a hung server and blacks out the cube (T165, `e3576a3`).
- LASERBOT research landed 12-17: T150-T154, T160, T161, T163, T164, T166, T167, T169, T170, T172, T173 (`docs/research/`).

## Next
- T249 is approved for one bundled T250 session, then re-lock `PAUSE.json`. T251 (step file and [sheet](docs/BENCH-SESSION.md)) is ready; T250 waits on Dave's go for the session and Nick's bench sitting.
- MICKEY queue: T168 session receipt.
- CLOUD queue: T145 waits on D6, T148/T149 are after v1; Media Picker + SVG Motion Converter build, T188, T206, T207 and T208 done ([Gate 3 rerun](docs/verification/gate3-rerun-12-29/SUMMARY.md)) (spec `docs/specs/media-picker-and-svg-motion-spec-v2.md`, M1-M4 decided by Dave 12-20, L26-L29).
- ANTIGRAVITY queue: T130 WiFi LaserCube, T137 IDN, T158 Ether Dream.

## Blocked
- Dave's decisions: T105 DMX strobe cap, T138 HeliosPRO, the USB cut-off relay (T163 R2), the Wicked interlock questions (T166), Nick's per-device USB power setting (T170), T4 SSH. (T22 burn speed floor decided 12-18: 0.02 units/s hard floor + warning band, built; hardware check T192. D3/T47 auto-reconnect decided 12-18: on.)
- T24 Davai / Next Steps Board: Mickey can't reach the Air or Dominic.
