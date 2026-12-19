# illixir live test: 2026-12-18 (evening, Philadelphia time)

**Result:** pass. The packaged Laser Live build drove the real LaserCube from Nick's laptop (illixir). It lit on all nine light cues, the camera confirmed light, and a hard Blackout turned the cube's output off in 68 ms. The cube is re-locked.

Nick was at the cube and E-stop throughout. Dave and Claude watched from Mickey over SSH and the camera feed.

## Setup

| Item | Value |
|---|---|
| Host | illixir (Lenovo 82H8, Windows 11 Pro 26H2 build 26300, i5-1155G7, 11.8 GB RAM), Tailscale 100.110.94.100 on nononsensephl |
| Build | Laser Live v0.9.0-test.2 packaged installer (`%LOCALAPPDATA%\Programs\Laser Live`). No source build needed. |
| Engine | `lasercube-control.exe serve --allow-usb --supervised --port 8766 --osc-port 9001 --cam-url http://127.0.0.1:8770/stream --lock-dir C:\Users\nickt\LaserCube-lock` |
| Cube | VID 1FC9 / PID 04D8, serial 431FD0D000000335, firmware 3.7, libusbK driver |
| USB | Selective suspend turned off (AC and DC = 0) |
| Camera | Laptop's Integrated Camera served as MJPEG on 127.0.0.1:8770, about 8 fps. Re-aimed at the closet target before firing. |
| Access | OpenSSH (winget OpenSSH.Preview 10.4), key-only, port 22 open to Tailscale addresses only |
| Lock | Cleared for the test (`5269933` on main, plus illixir's local lock folder), re-set after (`70979d8`) |

LaserOS was not running. Our engine was the only thing driving the cube.

## First light

Nick did the pre-fire chain (keys ON, E-stop OUT, interlock seated, green RESET once after two white flashes), then Arm and Laser on in the 8766 console.

| Readback | Value |
|---|---|
| Engine state | LASER ON, armed, watchdog OK |
| Cue | 1 Test Grid |
| Dimmer cap | 24% (started at 10%, raised in the console) |
| Cube output flag | ON |
| Samples per second | about 25,000 (7.07 M sent at the time of reading) |
| Lit fraction | 62–73% |
| Peak R/G/B | 61/61/61 (24% of 255, matches the cap) |
| Cube buffer | Draining, 100–113 of 768 free |
| Camera verdict | LIGHT, peak 213: "Sending light, cam sees LIGHT" |
| Health | 0 USB drops, thermal normal, 77 s of continuous emission |

## Supervised run

A script on illixir ([paces.ps1](paces.ps1)) stepped through every built-in cue for 6 s each (Clip Player skipped), then a soft Blank, then a hard Blackout. It never armed and never changed the dimmer. Log on illixir: `C:\Users\nickt\LaserCube-lock\paces-20261218-230940.log`.

| Step | State | Output | Samples/s | Lit | Peak RGB | Free in buffer | Camera |
|---|---|---|---|---|---|---|---|
| Cue 1 Test Grid | laser_on | on | 24,998 | 73% | 61/61/61 | 101 | LIGHT |
| Cue 2 RGB Circle | laser_on | on | 24,975 | 92% | 61/61/61 | 85 | LIGHT |
| Cue 3 Horizon Fan | laser_on | on | 25,601 | 76% | 61/61/61 | 84 | LIGHT |
| Cue 4 Tunnel | laser_on | on | 24,988 | 57% | 61/61/61 | 121 | LIGHT |
| Cue 5 Liquid Sheet | laser_on | on | 25,000 | 74% | 61/61/61 | 82 | LIGHT |
| Cue 6 Hex Polygon | laser_on | on | 24,998 | 85% | 61/61/61 | 98 | LIGHT |
| **Cue 7 RGB Bars** | laser_on | on | **18,827** | 61% | 61/61/61 | **768 (empty)** | LIGHT |
| Cue 8 LASER Text | laser_on | on | 25,046 | 45% | 0/61/19 | 84 | LIGHT |
| Cue 9 Blank / Park | laser_on | on | 24,997 | 0% | 0/0/0 | 127 | CAMERA MOVED |
| Cue 11 ILDA Test | laser_on | on | 25,000 | 74% | 61/61/61 | 116 | LIGHT |
| Back to Test Grid | laser_on | on | 25,000 | 69% | 61/61/61 | 93 | LIGHT |
| Soft Blank | armed | on | 24,977 | 0% | 0/0/0 | 80 | CAMERA MOVED |
| Pick Test Grid again | armed | on | 25,007 | 0% | 0/0/0 | 94 | CAMERA MOVED |
| **Hard Blackout** | disarmed | **off in 68 ms** | — | 0% | 0/0/0 | 63 | CAMERA MOVED |

0 USB drops and thermal normal for the whole run.

## Observations

### Working as designed

1. **The packaged installer is enough for a hardware test.** With `--allow-usb` on the command line, the packaged engine runs the cube with no Rust toolchain. (VS Build Tools got installed on illixir anyway during an abandoned source-build attempt; it isn't needed.)
2. **The watchdog cut the laser on its own.** At 04:03:19 UTC, between first light and the supervised run, the console's heartbeat went quiet for more than 1.23 s and the engine blacked out. The likely cause is the 8766 browser tab being in the background, where Windows browsers slow down page timers. That's the intended safety behaviour, but it will interrupt a show if the operator switches windows.
3. **Hard Blackout is fast.** The cube's own output flag read off 68 ms after the Blackout request.
4. **The camera check works when it's aimed.** With the laptop camera pointed at the target it read LIGHT on every lit cue, which is independent confirmation that light left the cube.
5. **Blank / Park and soft Blank send black while output stays enabled**, so the cube keeps scanning dark.
6. **The lock is honoured live.** After re-locking, the running engine reported "Hardware locked by DAVE" without a restart.

### Worth investigating

1. **RGB Bars runs short of data.** It was the only cue that fell below 25k samples/s (18,827) and the only one that let the cube's buffer run completely empty (768 of 768 free). Every other cue kept 80–127 slots free. The cube may briefly have had nothing to draw. Since USB showed no drops, the likely cause is how RGB Bars generates its points (too few points per frame, or too slowly), not the USB path. One sample only, so worth a repeat before acting.
2. **The camera says "CAMERA MOVED" when the scene goes dark.** On Blank, soft Blank and after Blackout it read CAMERA MOVED instead of DARK. The reference picture it compares against was taken with the beam on, so losing the beam looks like the view changed. Safety isn't affected, but the dark readings are misleading. Possible fix: take the reference while blanked, or treat "big brightness drop with output off" as DARK.
3. **After a soft Blank, picking a cue doesn't relight.** The engine stays ARMED and black until Laser on is pressed again. Probably intentional, but an operator expecting a cue to bring light back could think the cube has failed. Worth a decision and a line in the operator guide.
4. **Hidden console tab causes watchdog blackouts.** See point 2 above. Options: warn in the UI when the page goes hidden, or send the heartbeat from something browsers don't slow down.
5. **The dimmer went from 10% to 24% during the test** from the console. No problem tonight, but there's no record in this report of who raised it or why.

### Docs mismatch

- `HANDOFF.md` said to press the green RESET **twice**. The engine's own guidance (and what worked tonight) is **once, after the white light flashes twice**. Corrected in the same commit as this report.
- `tools/nick-pc/README.md` and `update.ps1` are hard-coded for DESKTOP-OAURU90. illixir now works too and isn't covered.

## Left running on illixir

- Hardware engine on 8766: locked, disarmed, output off, holding the cube's USB connection. Scheduled tasks `LaserCubeHW` and `LaserCubeUI` start it and the console.
- Camera MJPEG server on 8770 (camera light stays on). Its script lives in a Claude temp folder on illixir and may be cleaned up.
- SSH tunnel on Mickey to the camera (local port 8770).
