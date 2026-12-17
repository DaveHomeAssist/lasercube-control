# camwatch fixtures

Real frames from the webcam on Nick's PC (2026-12-17), downscaled from 1920x1080 (or
1280x720 after the 14:34 UTC camera restart) to 320x180 (`ffmpeg -i in.jpg -vf scale=320:180 -q:v 2 out.jpg`). `camwatch.py --selftest`
uses them; the expected verdicts live in `FIXTURE_BASELINE` / `FIXTURE_CASES` in
`camwatch.py`. The frames added for T17 (`lit_flood_1254.jpg` and the LED frames) keep full chroma
(`-vf scale=320:180,format=yuvj444p -q:v 2`): with 4:2:0 chroma the small green glints
blur away and the frames no longer show the false positive they were added for.

| File | Source frame | What it shows | Expected |
|---|---|---|---|
| `dark_led_a.jpg` | `frame11.jpg` (about 08:12) | Current view from behind the cube, laser dark; power LED glow on the cube's back face and E-stop, green spot on the floor by the wicker cabinet | baseline |
| `dark_led_b.jpg` `_c` `_d` | live snapshots, about 08:20 | Same view, laser dark | baseline |
| `dark_led_e.jpg` | live snapshot, about 08:20 | Same view, a person's leg at the left edge | `DARK` |
| `dark_led_f.jpg` | `lit_1797513003.jpg` | Same view; the old bright-green pixel counter called this "lit" (LED only) | `DARK` |
| `lit_flood_closeup.jpg` | `lit_1797512050.jpg` | Laser flare straight into the lens, whole frame green | `LIGHT(flood)` |
| `lit_fan_sideways.jpg` | `lit_1797512466.jpg` | Sideways view with a scanned beam fan by the cube | `CAMERA MOVED` vs the dark baseline (different view) |
| `lit_fan_moving.jpg` | `lit_1797512444.jpg` | Camera being carried, green beam streak across the frame | `CAMERA MOVED` vs the dark baseline |
| `lit_flood_1254.jpg` | `lit_1797512046.jpg` (12:54:06 UTC) | LaserOS light flooding the lens, whole frame green | `LIGHT(flood)` |

### LED false positives (T17)

The running watcher (`out/frames/`, local time UTC-5) called these `LIGHT` with no laser
lit. The baseline is still `dark_led_a` to `_d`, as it was for the running watcher: the
E-stop box was moved from in front of the cube to its left at about 14:09 UTC, so the
later frames also show the stale-baseline case. Expected: `DARK`; each reads `LIGHT`
again with the LED zone off (`--led-reach 0`).

| File | Source frame (UTC) | What it shows | Was |
|---|---|---|---|
| `dark_hand_glint.jpg` | `20261217-084145_light.jpg` (13:41:45) | Nick's hand by the LEDs, green on a fingertip | `LIGHT(dots)`, peak 56 |
| `dark_glint_cable.jpg` | `20261217-084235_light.jpg` (13:42:35) | LED glint on a cable by the power brick (the same glint fired on and off from 13:42 to 13:49) | `LIGHT(dots)`, peak 58 |
| `dark_hand_ledglow.jpg` | `20261217-090859_light.jpg` (14:08:59) | Arm over the cube moving the E-stop box; LED glow on the ottoman | `LIGHT(beam)`, 600 px, peak 66 to 75 |
| `dark_ledglow_estop_moved.jpg` | `20261217-090914_light.jpg` (14:09:14) | E-stop box now left of the cube; the power LED lights the ottoman where it stood | `LIGHT(beam)`, 800 px, peak 103 |
| `dark_ledglow_armed.jpg` | `20261217-091225_light.jpg` (14:12:25, after the 14:10:18 blackout) | Both back-panel LEDs lit (E-stop box armed) | `LIGHT(beam)`, 650 px, peak 99 |

### 1280x720 view (T17)

The camera restarted at 1280x720 at 14:34:17 UTC, looking at the back of the cube with
the tall white tower and the wicker cabinet behind it. The running watcher read
`LIGHT(beam)` on every frame from then on, laser off or on. Baseline: still `dark_led_a`
to `_d` (the stale baseline the watcher was using). The two `lit_720p_` frames come from
the camrec recording `lasercube-20261217-144812Z.mp4` (frame times from its `.csv`)
during Nick's PC test session (flags: A brightness sweep 14:48:25, B colour balance
14:48:57, C feature pass 14:49:16, D re-latch probes 14:50:27, E blackout latencies
14:51:15, F USB replug 14:51:45, final blackout 14:52:26).

| File | Source frame (UTC) | What it shows | Was, then now |
|---|---|---|---|
| `dark_720p_leds_143417.jpg` | `out/frames/20261217-093417_light.jpg` (14:34:17), kept at 1280x720 | Laser off; the cube's green and white status LEDs; tower unlit | `LIGHT(beam)` peak 106, now `DARK` |
| `dark_720p_green_corner_150022.jpg` | `out/frames/20261217-100022_light.jpg` (15:00:22) | Laser off, tower dark; a green object newly at the top-right edge (not light, and not the floor speck by the cabinet, which the baseline still masks) | `LIGHT(dots)` 11 px both before and after: known gap with the stale baseline, reported by `--selftest` as `GAP`; `DARK` against a baseline of this view; `DARK` with `--ignore "corner=1232,0,48,64"` at `--frame-size 1280x720` |
| `lit_720p_tower_green_144830.jpg` | recording, 14:48:30 | Brightness sweep: green laser light on the tower and the cabinet | `LIGHT(beam)` both |
| `lit_720p_magenta_tower_145144.jpg` | given to T17 as `neon_leds_no_beam_144744.jpg` ("14:51:44 UTC, no beam") | Magenta light on the tower and cabinet. Not a neon sign: in the recording that patch is grey (about 76,74,78) until 14:48:27, turns green 2 s after flag A, magenta 3 s after flag B, blinks with the D and E probes and goes dark at the final blackout. Laser lit. | `LIGHT(beam)` from the status LEDs only; now `DARK` against this baseline, and `LIGHT(glow)` with `--watch` and its own baseline (below) |

### 1280x720 view with its own baseline and `--watch` (T17)

Cut from the camrec recordings (`ffmpeg ... -vf scale=320:180,format=yuvj444p -q:v 2`) and
judged with `--frame-size 1280x720 --watch "tower=500,0,200,300"`, each against the
learned reference alone. Ground truth for whole recordings is
`recordings-20261217.truth.json` (see `eval_recording.py`).

| File | Recording time (UTC) | What it shows | Expected |
|---|---|---|---|
| `dark_720p_base_a.jpg` `_b` `_c` | 14:47:42, 14:47:52, 14:48:02 | Laser off before the session | baseline |
| `dark_720p_haze_150002.jpg` | 15:00:02.6 | Laser off, picture washed out while exposure settles (tower brightness +18) | `DARK` |
| `dark_720p_warm_150026.jpg` | 15:00:26.8 | Laser off, the room warms as a person walks in at the right (tower R+11 against the rolling reference) | `DARK` |
| `lit_720p_green10_144858.jpg` | 14:48:58.0 | Brightness sweep at its last step, 10% green (tower G+20) | `LIGHT` |
| `lit_720p_colour_balance_144912.jpg` | 14:49:12.6 | Colour balance: pink-white on the tower and cabinet | `LIGHT(glow)` (`DARK` without `--watch`) |

`dark_720p_leds_143417.jpg`, `dark_720p_green_corner_150022.jpg`,
`lit_720p_tower_green_144830.jpg` and `lit_720p_magenta_tower_145144.jpg` are judged in
this group too (`DARK`, `DARK`, `LIGHT`, `LIGHT(glow)`).

The two sideways/moving frames have no dark frame of the same view, so against the
current-view baseline the honest answer is `CAMERA MOVED`. Beam and dot detection on a
real background is tested by painting fans and dots onto `dark_led_e.jpg` and onto
`dark_ledglow_armed.jpg` (next to the ignored LED glow).
