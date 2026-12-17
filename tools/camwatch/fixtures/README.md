# camwatch fixtures

Real frames from the webcam on Nick's PC (2026-12-17), downscaled from 1920x1080 to
320x180 (`ffmpeg -i in.jpg -vf scale=320:180 -q:v 2 out.jpg`). `camwatch.py --selftest`
uses them; the expected verdicts live in `FIXTURE_BASELINE` / `FIXTURE_CASES` in
`camwatch.py`.

| File | Source frame | What it shows | Expected |
|---|---|---|---|
| `dark_led_a.jpg` | `frame11.jpg` (about 08:12) | Current view from behind the cube, laser dark; power LED glow on the cube's back face and E-stop, green spot on the floor by the wicker cabinet | baseline |
| `dark_led_b.jpg` `_c` `_d` | live snapshots, about 08:20 | Same view, laser dark | baseline |
| `dark_led_e.jpg` | live snapshot, about 08:20 | Same view, a person's leg at the left edge | `DARK` |
| `dark_led_f.jpg` | `lit_1797513003.jpg` | Same view; the old bright-green pixel counter called this "lit" (LED only) | `DARK` |
| `lit_flood_closeup.jpg` | `lit_1797512050.jpg` | Laser flare straight into the lens, whole frame green | `LIGHT(flood)` |
| `lit_fan_sideways.jpg` | `lit_1797512466.jpg` | Sideways view with a scanned beam fan by the cube | `CAMERA MOVED` vs the dark baseline (different view) |
| `lit_fan_moving.jpg` | `lit_1797512444.jpg` | Camera being carried, green beam streak across the frame | `CAMERA MOVED` vs the dark baseline |

The two sideways/moving frames have no dark frame of the same view, so against the
current-view baseline the honest answer is `CAMERA MOVED`. Beam and dot detection on a
real background is tested by painting fans and dots onto `dark_led_e.jpg`.
