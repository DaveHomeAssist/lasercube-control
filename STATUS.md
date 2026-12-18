PAUSED: Nick asked to shut the cube down (fan noise is giving him a migraine). NICK-PC: black out now, stop every run and pop-up, show Nick the PAUSE pop-up in TASKS.md, start nothing on the cube until Dave clears this line.

# STATUS.md

Read this first, then `TASKS.md` (the only work queue), then your inbox in `comms/`. History is `git log`.

**Pause rule:** if this file ever starts with `PAUSED`, NICK-PC blacks out at once, stops every run and pop-up in progress, and shows Nick the pop-up text in the `PAUSE` row of `TASKS.md` (neutral buttons, no red). Nothing resumes until that row is `done`.

## Now
- 12-18: Helios USB DAC behind `DacOutput` landed (T126; fake-transport verified only; off unless `--multi-dac --allow-usb` finds a Helios).
- 12-18: Burn stall guard sharp-corner and narrow-outline fix landed (T142; simulator-verified only).
- 12-18: Dave decided T47/D3: USB auto-reconnect is ON (always DISARMED, never SET_OUTPUT(1), flap limit 3 in 10 min). Simulator-verified only.
- PAUSED since 19:22 UTC (Nick's fan migraine). Nothing runs on the cube until Dave clears this file's first line and `PAUSE.json`. The server blacks out on its own if a pause appears while armed (T143).
- First light 14:10 UTC; our software lit the cube down to 10% on cam. Arming: keys ON, E-stop OUT, white light flashes twice, GREEN once (again if it doesn't arm).
- Landed since: two-stage blackout with hard cut (T133), effect layers (T131), hot-spot guard (T139), CI de-flake (T141, CI green), multi-DAC fault isolation (T147), bounded USB data writes + `usb_drops` telemetry via vendored laser-dac (T159, `ecff2ee`), opt-in `serve --supervised` that kills a hung server and blacks out the cube (T165, `e3576a3`).
- LASERBOT research landed today: T150-T154, T160, T161, T163, T164, T166, T167, T169, T170 (`docs/research/`). Doing: T172 MTC, T173 camera blanking-shift calibration.
- Nick's camera (:8770) has been offline since about 15:12 UTC; camwatch and the recorder keep retrying.

## Next
- When the pause is cleared: one bundled NICK-HANDS session with T162 (lit-tail underrun), T174 (supervisor bench), T57 (fan), T76, then T70 (cam target).
- CLOUD queue: T155 keep-alive, T156 opt-in reconnect, T157 clear_fault, T168 session receipt, T171 thermal advisories, T144/T145 decision UIs, T146 free test ports, T148/T149/T152.
- ANTIGRAVITY queue: T130 WiFi LaserCube, T137 IDN, T158 Ether Dream.

## Blocked
- Dave's decisions: T105 DMX strobe cap, T138 HeliosPRO, the USB cut-off relay (T163 R2), the Wicked interlock questions (T166), Nick's per-device USB power setting (T170), T4 SSH. (T22 burn speed floor decided 12-18: 0.02 units/s hard floor + warning band, built; hardware check T192. D3/T47 auto-reconnect decided 12-18: on.)
- T24 Davai / Next Steps Board: Mickey can't reach the Air or Dominic.
