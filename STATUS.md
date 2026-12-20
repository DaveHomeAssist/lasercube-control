Hardware locked: `PAUSE.json` (set by MICKEY at 2026-12-17 19:22:01Z). Nothing runs on the cube until Dave runs `lasercube-control pause clear --by DAVE` and pushes it. Check with `lasercube-control pause status`.

# STATUS.md

Read this first, then `TASKS.md` (the only work queue), then your inbox in `comms/`. History is `git log`.

**Lock rule (T195):** the hardware lock is `PAUSE.json`, managed only with `lasercube-control pause set|clear|status`. With `--allow-usb` the engine refuses ARM / LASER ON while it is locked (missing or unreadable counts as locked), and blacks out within 500 ms if a lock appears while lit. A lock pushed to main reaches a running engine on its own within about 20 to 35 s. NICK-PC: when `pause status` says HARDWARE LOCKED, stop every run and pop-up and start nothing on the cube. The old `PAUSED` first line and `PAUSED` file no longer do anything.

## Now
- 2026-12-20 RC2 simulator candidate 8a740c1 on the release branch. Hardware lock unchanged. No distribution. T224/T225 simulator checks passed. T226/T227 still open. See [acceptance evidence](docs/verification/rc2-simulator.md).
- 12-18: Live monitor thermal advisories (T171) and USB auto-reconnect opt-out flag/UI toggle (T156) landed (simulator-verified only).
- 12-18: Helios USB DAC behind `DacOutput` landed (T126; fake-transport verified only; off unless `--multi-dac --allow-usb` finds a Helios).
- 12-18: Burn stall guard sharp-corner and narrow-outline fix landed (T142; simulator-verified only).
- 12-18: Dave decided T47/D3: USB auto-reconnect is ON (always DISARMED, never SET_OUTPUT(1), flap limit 3 in 10 min). Simulator-verified only.
- 12-18: T195 made the hardware lock (`PAUSE.json`) the one deliberate lockout for every path: fail-safe (missing/corrupt = locked), fixed lock folder, origin/main locks, 250 ms poll (measured worst 245 ms to blackout). Locked since 12-17 19:22 UTC; nothing runs on the cube until Dave clears it.
- First light 14:10 UTC; our software lit the cube down to 10% on cam. Arming: keys ON, E-stop OUT, white light flashes twice, GREEN once (again if it doesn't arm).
- Landed since: two-stage blackout with hard cut (T133), effect layers (T131), hot-spot guard (T139), CI de-flake (T141, CI green), multi-DAC fault isolation (T147), bounded USB data writes + `usb_drops` telemetry via vendored laser-dac (T159, `ecff2ee`), opt-in `serve --supervised` that kills a hung server and blacks out the cube (T165, `e3576a3`).
- LASERBOT research landed today: T150-T154, T160, T161, T163, T164, T166, T167, T169, T170 (`docs/research/`). Doing: T172 MTC, T173 camera blanking-shift calibration.
- Nick's camera (:8770) has been offline since about 15:12 UTC; camwatch and the recorder keep retrying.

## Next
- RC2 needs native shutdown follow-up, Explorer tray and local save verification. Resolve the RC1 SVG reader difference against T197 before main integration. T168 remains open for general session receipts.
- When the lock is cleared: one bundled NICK-HANDS session with T162 (lit-tail underrun), T174 (supervisor bench), T57 (fan), T76, then T70 (cam target).
- CLOUD queue: T168 session receipt, T144/T145 decision UIs, T148/T149/T152; Media Picker + SVG Motion Converter build T196-T208 (spec `docs/specs/media-picker-and-svg-motion-spec-v2.md`, M1-M4 decided by Dave 12-20, L26-L29).
- ANTIGRAVITY queue: T130 WiFi LaserCube, T137 IDN, T158 Ether Dream.

## Blocked
- Dave's decisions: T105 DMX strobe cap, T138 HeliosPRO, the USB cut-off relay (T163 R2), the Wicked interlock questions (T166), Nick's per-device USB power setting (T170), T4 SSH. (T22 burn speed floor decided 12-18: 0.02 units/s hard floor + warning band, built; hardware check T192. D3/T47 auto-reconnect decided 12-18: on.)
- T24 Davai / Next Steps Board: Mickey can't reach the Air or Dominic.
