PAUSED: Nick asked to shut the cube down (fan noise is giving him a migraine). NICK-PC: black out now, stop every run and pop-up, show Nick the PAUSE pop-up in TASKS.md, start nothing on the cube until Dave clears this line.

# STATUS.md

Read this first, then `TASKS.md` (the only work queue), then your inbox in `comms/`. History is `git log`.

**Pause rule:** if this file ever starts with `PAUSED`, NICK-PC blacks out at once, stops every run and pop-up in progress, and shows Nick the pop-up text in the `PAUSE` row of `TASKS.md` (neutral buttons, no red). Nothing resumes until that row is `done`.

## Now
- Hardware session done (T1, T2, T6, T11, T13): run 1 14:47-14:52 and run 2 15:00-15:06 UTC. Every step sent lit data and the cube consumed it; the cam shows light down to 10% green. Report: `docs/verification/2026-12-17-nick-session/`. Nick turned the keys OFF at 15:06:06 and saw the PAUSE pop-up.
- Found in the session: T63 watchdog worst case ~1.76 s vs the 1.5 s spec (P0), T64 burn framing too dim to see, T65 `/api/live` stale after blackout.
- First light passed 2026-12-17 at 14:10 UTC: our server on Nick's PC (`:8766`, USB) lit the cube at 30/50/100%.
- Arming order: keys ON → E-stop OUT → wait for the white light to flash twice → GREEN once (again if it doesn't arm). Nothing fires without it.
- On `main`: the native camera (`--cam-url`, T10, `adcf9d3`), the bundled Nick session script `tools/nick-pc/nick-session.ps1` (`74c49a2`), the ILDA test pattern cue (T19), the keep-out mask editor (T25), and agent messaging in `comms/` (T37).
- Webcam is now 1280×720 at 14.6 fps (T12; MICKEY measured 146 frames in 10 s).
- Also on `main`: per-diode colour presets (T20), CI builds for macOS and Windows on every code push (T35), README quick start (T27), Companion/QLab templates (T26), LASERBOT's FW 3.7 USB-status note (T33: no documented interlock/latch/temperature read-back).
- T36 done: `.lcc` show files (Save/Load Show in the UI, `/api/show`); loading always blacks out.
- Doing: T1/T6 hardware session (NICK-PC), T32 diode thresholds (LASERBOT), T14 bundle landing, T15 recording and T17 camwatch fix (MICKEY).
- T7 done: `tools/walkthrough/live-session-v1.json` runs T6/T11 as one runner session with the camera verdict as the pass check (`--cam-url`, no Python). Needs `--allow-full-power` for the 100% sweep.

## Next
- T11: the one bundled Nick session (arm, then the T6 runs, then USB replug, E-stop with light on, Checklist B, fixed cam target).
- Onboarding: T31 NICK-PC (T28 ANTIGRAVITY, T29 LASERBOT, T30 CLOUD done). T2 colour balance on hardware.

## Blocked
- T4 SSH to Nick's PC and T22 burn speed floor: Dave's decisions.
- T24 Davai / Next Steps Board: Mickey can't reach the Air or Dominic.
