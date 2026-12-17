# Nick-PC bundled hardware session, 2026-12-17

Script: `tools/nick-pc/nick-session.ps1`. Server: `lasercube-control serve --allow-usb --port 8766`, 25 kpps. One `nick-gate` arm (keys ON, E-stop OUT, GREEN after the white light flashes twice), then hands-free, then three DONE pop-ups. Times are UTC. `peak` is the highest R/G/B byte the cube received in the last frame; `lit` is the lit share of samples; `out` is the cube's `0x81` read-back. Camera lit/dark per step is MICKEY's (T16).

Note for camera matching: `camwatch.py` counts only green-dominant pixels, so the white steps of run 1 (phase B and C) read dark there by design. Run 2 repeats C onwards in green.

## Run 1 (14:47-14:52 UTC, phases A-F, stopped at the USB DONE by a script bug)

| phase | step | start | end | peak R/G/B | lit | sps | out | state | verdict / note |
|---|---|---|---|---|---|---|---|---|---|
| A | sweep 100% | 14:48:26.298Z | 14:48:29.382Z | 0/255/0 | 51% | 23305 | True | laser_on | Sending light, cube consuming |
| A | sweep 90% | 14:48:29.416Z | 14:48:32.510Z | 0/230/0 | 45% | 24494 | True | laser_on | Sending light, cube consuming |
| A | sweep 80% | 14:48:32.530Z | 14:48:35.589Z | 0/204/0 | 52% | 24215 | True | laser_on | Sending light, cube consuming |
| A | sweep 70% | 14:48:35.596Z | 14:48:38.680Z | 0/179/0 | 46% | 24970 | True | laser_on | Sending light, cube consuming |
| A | sweep 60% | 14:48:38.687Z | 14:48:41.740Z | 0/153/0 | 53% | 24969 | True | laser_on | Sending light, cube consuming |
| A | sweep 50% | 14:48:41.746Z | 14:48:44.789Z | 0/128/0 | 54% | 25002 | True | laser_on | Sending light, cube consuming |
| A | sweep 40% | 14:48:44.795Z | 14:48:47.850Z | 0/102/0 | 51% | 24999 | True | laser_on | Sending light, cube consuming |
| A | sweep 30% | 14:48:47.857Z | 14:48:50.909Z | 0/77/0 | 45% | 25120 | True | laser_on | Sending light, cube consuming |
| A | sweep 20% | 14:48:50.914Z | 14:48:53.977Z | 0/51/0 | 45% | 25447 | True | laser_on | Sending light, cube consuming |
| A | sweep 10% | 14:48:53.984Z | 14:48:57.059Z | 0/26/0 | 54% | 24967 | True | laser_on | Sending light, cube consuming |
| B | defaults @ 10% | 14:48:57.183Z | 14:49:01.284Z | 26/26/26 | 83% | 24960 | True | laser_on | Sending light, cube consuming |
| B | min 0.2 RGB @ 10% | 14:49:01.294Z | 14:49:05.343Z | 71/71/71 | 81% | 25000 | True | laser_on | Sending light, cube consuming |
| B | defaults @ 20% | 14:49:05.350Z | 14:49:09.387Z | 51/51/51 | 79% | 24985 | True | laser_on | Sending light, cube consuming |
| B | min 0.2 RGB @ 20% | 14:49:09.392Z | 14:49:13.455Z | 92/92/92 | 80% | 25000 | True | laser_on | Sending light, cube consuming |
| B | defaults restored @ 50% | 14:49:13.468Z | 14:49:16.533Z | 128/128/128 | 83% | 25002 | True | laser_on | Sending light, cube consuming |

## Run 2 (15:00-15:06 UTC, phases C-F, every lit step green-only so camwatch can judge it)

| phase | step | start | end | peak R/G/B | lit | sps | out | state | verdict / note |
|---|---|---|---|---|---|---|---|---|---|
| C | cue pad 1 | 15:00:33.876Z | 15:00:36.978Z | 0/128/0 | 54% | 24887 | True | laser_on | Sending light, cube consuming |
| C | cue pad 2 | 15:00:37.037Z | 15:00:40.088Z | 0/128/0 | 59% | 24995 | True | laser_on | Sending light, cube consuming |
| C | cue pad 3 | 15:00:40.094Z | 15:00:43.156Z | 0/128/0 | 42% | 24979 | True | laser_on | Sending light, cube consuming |
| C | cue pad 4 | 15:00:43.163Z | 15:00:46.232Z | 0/128/0 | 54% | 25003 | True | laser_on | Sending light, cube consuming |
| C | cue pad 5 | 15:00:46.240Z | 15:00:49.290Z | 0/128/0 | 55% | 24998 | True | laser_on | Sending light, cube consuming |
| C | cue pad 6 | 15:00:49.297Z | 15:00:52.364Z | 0/128/0 | 48% | 24993 | True | laser_on | Sending light, cube consuming |
| C | cue pad 7 | 15:00:52.370Z | 15:00:55.395Z | 0/128/0 | 23% | 24999 | True | laser_on | Sending light, cube consuming |
| C | cue pad 8 | 15:00:55.400Z | 15:00:58.477Z | 0/128/0 | 65% | 24994 | True | laser_on | Sending light, cube consuming |
| C | cue pad 9 | 15:00:58.491Z | 15:01:01.536Z | 0/0/0 | 0% | 10678 | True | laser_on | Sending black (no light in the data); blank/park: expect dark, output still on |
| C | clip player: load SVG + cue 10 | 15:01:01.557Z | 15:01:05.667Z | 0/128/0 | 91% | 24999 | True | laser_on | Sending light, cube consuming |
| C | OSC /lasercube/cue/3 | 15:01:05.677Z | 15:01:08.775Z | 0/128/0 | 46% | 25313 | True | laser_on | Sending light, cube consuming |
| C | OSC /lasercube/dimmer 0.2 | 15:01:08.782Z | 15:01:11.831Z | 0/51/0 | 43% | 24889 | True | laser_on | Sending light, cube consuming |
| C | OSC /lasercube/dimmer 0.6 | 15:01:11.836Z | 15:01:14.876Z | 0/153/0 | 37% | 25119 | True | laser_on | Sending light, cube consuming |
| C | test grid @ 50% (reference) | 15:01:14.910Z | 15:01:17.986Z | 0/128/0 | 47% | 25000 | True | laser_on | Sending light, cube consuming |
| C | flip X | 15:01:17.991Z | 15:01:21.073Z | 0/128/0 | 54% | 24997 | True | laser_on | Sending light, cube consuming |
| C | flip X + Y | 15:01:21.078Z | 15:01:24.132Z | 0/128/0 | 51% | 24898 | True | laser_on | Sending light, cube consuming |
| C | flips restored | 15:01:24.140Z | 15:01:26.224Z | 0/128/0 | 52% | 24997 | True | laser_on | Sending light, cube consuming |
| C | scale 0.5 x 0.5 | 15:01:26.232Z | 15:01:29.302Z | 0/128/0 | 45% | 24999 | True | laser_on | Sending light, cube consuming |
| C | scale 0.5 + offset x +0.4 | 15:01:29.309Z | 15:01:32.395Z | 0/128/0 | 34% | 24998 | True | laser_on | Sending light, cube consuming |
| C | scale/offset restored | 15:01:32.463Z | 15:01:34.580Z | 0/128/0 | 47% | 25013 | True | laser_on | Sending light, cube consuming |
| C | keep-in zone: right half only | 15:01:34.588Z | 15:01:37.668Z | 0/128/0 | 41% | 24998 | True | laser_on | Sending light, cube consuming; lit should drop |
| C | keep-in restored | 15:01:37.674Z | 15:01:39.744Z | 0/128/0 | 46% | 25001 | True | laser_on | Sending light, cube consuming |
| C | keep-out mask: centre square | 15:01:39.770Z | 15:01:42.834Z | 0/128/0 | 28% | 24997 | True | laser_on | Sending light, cube consuming; lit should drop |
| C | keep-out restored | 15:01:42.839Z | 15:01:44.910Z | 0/128/0 | 51% | 25014 | True | laser_on | Sending light, cube consuming |
| D | session end (server killed, output left on) | 15:01:46.008Z | 15:01:46.077Z |  |  |  |  |  | cue 9 blank first; no SET_OUTPUT(0) |
| D | probe resume | 15:01:49.112Z | 15:01:55.589Z |  |  |  |  |  | R1 session end: reopen USB, enable, stream lit 6 s |
| D | probe idle | 15:01:57.629Z | 15:02:16.385Z |  |  |  |  |  | R2 idle: lit 4 s, 8 s with output on and no samples, lit 6 s |
| D | probe off-on | 15:02:18.408Z | 15:02:32.160Z |  |  |  |  |  | R3 SET_OUTPUT(0) 3 s then SET_OUTPUT(1), lit 6 s |
| E | R4 server reconnect + LASER ON 50% | 15:02:32.905Z | 15:02:38.011Z | 0/128/0 | 54% | 24968 | True | laser_on | Sending light, cube consuming; connect sends SET_OUTPUT(0) |
| E | API blackout (Space/Esc path) | 15:02:38.040Z | 15:02:43.087Z |  |  |  |  |  | software off after 74 ms, cube read-back off + no lit samples after  ms |
| E | OSC /lasercube/blackout | 15:02:48.185Z | 15:02:53.208Z |  |  |  |  |  | software off after 44 ms, cube read-back off + no lit samples after  ms |
| E | watchdog (heartbeat stopped) | 15:02:58.299Z | 15:03:03.316Z |  |  |  |  |  | software off after 1506 ms, cube read-back off + no lit samples after  ms (from last heartbeat; limit 1500) |
| F | grid ON before USB replug | 15:03:07.490Z | 15:03:09.533Z | 0/128/0 | 45% | 25015 | True | laser_on | Sending light, cube consuming |
| F | USB replugged | 15:03:41.824Z | 15:03:44.020Z |  |  |  |  |  | usb_connected=True |
| F | R5 after replug: LASER ON (no GREEN) | 15:03:44.027Z | 15:03:50.107Z | 0/128/0 | 51% | 24787 | True | laser_on | Sending light, cube consuming; camwatch: light back = replug does not latch |
| F | E-stop done; burn mode + framing queued | 15:04:24.832Z | 15:04:24.918Z |  |  |  |  |  | state=disarmed |
| F | burn framing preview (no job) | 15:05:40.814Z | 15:05:46.941Z | 0/6/0 | 90% | 25021 | True | laser_on | Sending light, cube consuming; framing_power_cap applies |

## Re-latch probe windows (run 2, `examples/light_probe.rs`, green 128, server stopped)

| probe | event | UTC |
|---|---|---|
| resume | SET_OUTPUT(1) -> Ok(0) | 15:01:49Z |
| resume | LIT START | 15:01:49Z |
| resume | LIT END (blank point held, output left ON, no SET_OUTPUT(0)) | 15:01:55Z |
| idle | opened: fw=Some(3).Some(7) max_rate=Some(64000) ring=Some(768)/Some(768) out=Some(1)  variant=idle 6s level=128 color=green | 15:01:57Z |
| idle | SET_OUTPUT(1) -> Ok(0) | 15:01:57Z |
| idle | LIT START | 15:01:57Z |
| idle | IDLE START (output on, no samples, ring drains) | 15:02:02Z |
| idle | IDLE END out=Some(1) ring_free=Some(768) | 15:02:10Z |
| idle | LIT START (after idle) | 15:02:10Z |
| idle | LIT END (blank point held, output left ON, no SET_OUTPUT(0)) | 15:02:16Z |
| off-on | SET_OUTPUT(1) -> Ok(0) | 15:02:18Z |
| off-on | LIT START | 15:02:18Z |
| off-on | SET_OUTPUT(0) -> Ok(0) | 15:02:22Z |
| off-on | SET_OUTPUT(1) -> Ok(0) | 15:02:25Z |
| off-on | LIT START (after SET_OUTPUT 0 then 1) | 15:02:25Z |
| off-on | LIT END (blank point held, output left ON, no SET_OUTPUT(0)) | 15:02:32Z |

## Nick's steps (run 2)

| step | UTC |
|---|---|
| gate: Yes, now | 15:00:25 |
| gate: Done (armed) | 15:00:32 |
| USB replug DONE | 15:03:41 |
| E-stop with light on DONE | 15:04:24 |
| GREEN re-arm for burn framing DONE | 15:05:40 |
| all done, keys OFF | 15:06:06 |
