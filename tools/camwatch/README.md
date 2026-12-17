# camwatch: is the laser actually emitting?

`camwatch.py` watches the webcam on Nick's PC (MJPEG at
`http://100.123.118.113:8770/stream`, about 2 frames/s at 1920x1080) and says
whether laser light is visible:

| Verdict | Meaning | `--once` exit |
|---|---|---|
| `DARK` | No laser light outside the masked hot spots and the LED zone | 0 |
| `LIGHT(beam)` / `LIGHT(dots)` / `LIGHT(flood)` | A beam fan or line, dots on surfaces, or green flooding the frame | 1 |
| `LIGHT(glow)` | Light of any colour (white, magenta, green ...) on a `--watch` surface | 1 |
| `CAMERA MOVED` | The view no longer matches the baseline (camera carried or bumped) | 2 |
| `NO SIGNAL` | No frame (network, HTTP or decode error) or a black or blank frame | 2 |

It is **read-only**: it only GETs the stream, never POSTs anything, and has no
connection to the laser or the control app. It is evidence for a person to look
at, not a safety interlock. The keys, the E-stop and the software blackout
stay the only ways to stop emission.

Requirements: Python 3.10+ (stdlib only) and `ffmpeg` on PATH for JPEG decode.

## Quick start

```sh
cd tools/camwatch

# 1. With the laser OFF, learn the dark baseline (5 frames, saved to out/baseline.json)
python3 camwatch.py --learn

# 2. Watch: one line every 2 s, JSON log, frames saved on LIGHT / CAMERA MOVED
python3 camwatch.py

# 3. From another script: one verdict, exit code 0 dark / 1 light / 2 moved or no signal
python3 camwatch.py --once --json

# Self-test (synthetic frames plus the real webcam fixtures, no network)
python3 camwatch.py --selftest

# Score camwatch against today's recordings (needs the camrec .mp4 + .csv files)
python3 eval_recording.py fixtures/recordings-20261217.truth.json
```

With the 1280x720 camera of 2026-12-17 (view from 14:34 to 15:00 UTC), watch the
tower the beam lands on so that white and magenta light count too; re-learn with the
laser off whenever the camera is re-aimed, and pick the box again from a current frame:

```sh
python3 camwatch.py --relearn --frame-size 1280x720 --watch "tower=500,0,200,300"
```

### Running beside `lasercube-control` on Nick's PC (Windows)

Start `camwatch.py` against the local webcam stream (`http://127.0.0.1:8770/stream`) so it continuously writes `out\camwatch.jsonl`, then pass `--camwatch-log` to `lasercube-control.exe serve`:

```powershell
# Terminal 1: run camwatch against the local stream
cd C:\Users\nickt\Code\lasercube-control\tools\camwatch
python camwatch.py --url http://127.0.0.1:8770/stream --out out

# Terminal 2: run the server with live camera verdicts in GET /api/live and the UI
cd C:\Users\nickt\Code\lasercube-control
target\debug\lasercube-control.exe serve --allow-usb --port 8766 --camwatch-log tools\camwatch\out\camwatch.jsonl
```

If no baseline exists, the watcher learns one first (`--relearn` forces a fresh
one). Learn it **with the laser off**: anything steady during learning goes into the
mask and is ignored afterwards. The learn step prints a warning when a learning frame
already looks lit, when the mask is larger than 8% of the frame, or when the learning
frames disagree.

Sample output:

```
08:34:02  DARK            light=0 green=1392 up=0 blob=0 abs=1107 cast=-1.6(-0.2) chg=0% ncc=1.00 mask=3093 Y=87
08:34:43  LIGHT(flood)    light=51781/pk165 green=54008 up=592 blob=51781 abs=54006 cast=+96.8(+98.6) chg=57% ncc=0.28 mask=2879 Y=82
08:34:43  CAMERA MOVED    light=2798/pk155 ... chg=72% ncc=0.17 mask=2879 Y=122  [ncc 0.17, 72% of blocks changed, view shifted ~47px]
```

Fields: `light` strong laser-like pixels outside the mask (with the peak strength),
`green` green-dominant pixels in the whole frame (LED glow included), `up` pixels that
got greener than the baseline, `blob` largest light blob, `led` light set aside as LED
light in the LED zone (with its peak; shown only when there is some), `abs` largest green
blob ignoring the mask, `cast` frame green cast (and change vs the baseline), `chg` share
of changed 8x9 blocks, `ncc` block correlation with the baseline, `mask` masked
pixels, `Y` mean brightness.

## Modes and options

| Option | What it does |
|---|---|
| (none) | Watch until Ctrl-C; `--interval` (default 2 s), `--duration S`, `--count N` |
| `--once` | Judge one frame; prints the line (and the JSON record with `--json`); exit code as above |
| `--learn` | Learn a baseline (`--learn-frames`, default 5, `--learn-interval`, default 1 s) and exit |
| `--files a.jpg ...` | Judge local JPEGs; `--baseline-from d1.jpg d2.jpg ...` learns the baseline from files |
| `--selftest` | Synthetic tests plus real-fixture tests; exit 0 when all pass |
| `--url` | Stream URL; a single-JPEG URL (e.g. `.../snapshot.jpg`) also works |
| `--out DIR` | Output directory (default `tools/camwatch/out/`, git-ignored) |
| `--baseline FILE`, `--no-baseline` | Baseline location (default `OUT/baseline.json`), or don't load/save one |
| `--roi [NAME=]X,Y,W,H` | Focus on regions; see below |
| `--ignore [NAME=]X,Y,W,H` | Light inside these boxes never counts (same coordinates as `--roi`), e.g. a lamp or a screen |
| `--watch [NAME=]X,Y,W,H` | Surface the beam lands on (same coordinates as `--roi`): light of any colour there reads `LIGHT(glow)`; see How it decides, step 5 |
| `--watch-chroma`, `--watch-luma`, `--roll-s` | Watch thresholds (default 15, 25) and rolling reference window (default 120 s) |
| `--led-reach K` | LED zone size, K x sqrt(hot spot px) analysis px (default 0.6, about 32 px for the cube); 0 turns it off |
| `--relearn-after N` | Opt-in: re-learn automatically after N settled CAMERA MOVED frames (default off) |
| `--no-save` | Don't save frames |

Output in `OUT/`:

- `camwatch.jsonl`: one JSON record per frame (verdict, exit code, every measure, per-ROI stats)
  plus `baseline`/`rebaseline` events.
- `frames/YYYYmmdd-HHMMSS_light.jpg` / `_camera_moved.jpg`: the full-resolution frame,
  saved when the verdict changes to LIGHT or CAMERA MOVED (`--once`: whenever it is one).
- `baseline.json` and `baseline_mask.jpg`: the baseline, and a picture of it with the
  mask in magenta, the glow ring tinted pink and the LED zone tinted blue. Check this
  picture after learning: the beam's landing area should be outside the blue zone.

## ROIs

```sh
python3 camwatch.py --once --json --roi "cabinet=930,0,300,450" --roi "floor=900,350,500,250;left=0,0,0.2,1"
```

A ROI is `x,y,w,h` in source-frame pixels (`--frame-size`, default 1920x1080) or, when
every value is 1 or less, in fractions of the frame. `--ignore` boxes use the same form.
Every frame is analysed at 320x180 whatever the camera sends, and boxes are converted to
that grid, so they follow the frame rather than the pixel count: with the camera at
1280x720, pass `--frame-size 1280x720` with pixel boxes, or use fractions. The LED zone is
learned in the 320x180 grid and needs no setting. With ROIs, beams and dots count only
inside them; flood and camera-move checks stay frame-wide. Every record gets a `rois`
list with, per ROI: `box` (analysis grid), `px`, `masked_px`, `light_px`, `peak`,
`green_px`, `mean_rgb`, `cast`, `luma`, and against the baseline `cast_delta`,
`luma_delta` and `diff` (mean absolute brightness change), all over unmasked pixels.
The compact line shows `roi=name:light/green,...`.

## How it decides

Each frame is decoded and scaled to 320x180
(`ffmpeg -i pipe:0 -vf scale=320:180 -f rawvideo -pix_fmt rgb24 pipe:1`).

1. **Hot-spot mask (baseline).** Pixels that are green-dominant (G >= 60 and
   G - max(R, B) >= 30) in at least 80% of the learning frames are masked, then grown
   by 3 px. In the current view that covers the cube's power LED, the green glow it
   throws on the cube's back face and the E-stop, and the constant green spot on the
   floor at the foot of the wicker cabinet (about x 1000-1040, y 390-430 full-res).
   A 6 px ring around the mask is where the LED glow wanders from frame to frame.
2. **Light pixels.** Outside the mask: green-dominant pixels, plus pixels whose G rose
   at least 30 above the baseline and at least 20 more than R and B rose ("green gain",
   which catches green light on the orange floor or the wicker, where it never turns
   green-dominant). Each gets a strength (its green excess).
3. **Blobs.** Light pixels are grouped into 8-connected blobs. Blobs under 3 px are noise.
   Blobs with 75% or more of their pixels in the glow ring are LED-glow drift. Blobs whose
   peak strength is under 55 are scene noise (dark frames peak at 30 to 50; laser light at
   60 or more even when faint). `LIGHT` when the remaining pixels reach 8 plus the noise
   seen while learning: `beam` for a blob of 40 px or more (or a long thin one: 12 px or
   more, bounding box 4:1), else `dots`.
4. **LED zone.** The cube's back-panel LEDs light up whatever is near them: the cube's
   back face and the ottoman under it, a second LED that lights when the E-stop box is
   armed, glints on cables, a hand reaching in. On 2026-12-17, with no laser lit, these read
   `LIGHT(beam)` (one compact blob of 600 to 900 px, peak 65 to 107) and `LIGHT(dots)`
   (glints of 11 to 19 px, peak 55 to 74). Around each hot spot of the mask the watcher keeps a
   zone that reaches 0.6 x sqrt(hot spot px) (about 32 px, 190 px at 1080p, for the cube's
   2900 px hot spot; about 6 px, like the glow ring, for a small speck). A blob is LED
   light when 75% or more of it is in the zone, it is compact (not long and thin, and it
   fills at least 25% of its bounding box, so fans and scattered dots never qualify) and it
   is no bigger than the hot spot. LED light is logged as `led_px` / `led_peak` and does not
   make a `LIGHT` verdict. The zone is a distance around the learned hot spot, so it follows
   the cube when the camera is re-aimed and a fresh baseline is learned; `--led-reach`
   changes it and `--ignore` adds fixed boxes. Temporal stability is deliberately not used
   to drop light: a laser dot held still (a single-point or brightness-sweep pattern) is as
   steady as an LED.
5. **Watch regions (`--watch`).** Steps 2 to 4 see green only. On a watched surface
   (the white tower the beam lands on) the mean colour is compared with a dark reference:
   the median of the `DARK` samples of the last 120 s, seeded from the baseline, so slow
   drift (daylight, a sun patch moving onto the tower) moves the reference and a fast rise
   stands out. The rest of the frame gives the camera's own exposure and white-balance
   change, which is taken out, and so is any even brightening of the region (haze,
   auto-exposure). What is left is light added in a colour: `LIGHT(glow)` when one
   channel gained 15 or more, or the region's brightness rose 25 more than the room's.
   On the tower (200x300 at x 500, y 0 of the 1280x720 frame) on 2026-12-17: laser off
   reached 11.6 (the room warming as a person walked in) and brightness +17.9 (exposure
   settling); the 10% green sweep step reads +20, colour balance and magenta +30 to +100.
   Frames that read `LIGHT` or `CAMERA MOVED` never feed the reference, and the line
   shows `watch=tower:B+58/Y+26` (strongest channel gain / brightness rise).
6. **Flood.** Frame green cast = mean G - (mean R + mean B) / 2. `LIGHT(flood)` at
   +30 absolute (works with no baseline or a moved camera) or +12 above the baseline.
7. **Camera moved.** Brightness on a 40x20 block grid is compared with the baseline:
   `CAMERA MOVED` when the correlation drops below 0.6 **and** more than 45% of blocks
   changed (exposure-compensated with the median block ratio), or when a global shift
   search finds the whole view moved by 8 px or more (about 48 px at 1080p) and the
   shift explains the change. A person sitting at the left edge changes only the blocks
   they cover and does not shift the view, so they stay `DARK` up to about half the frame.
   Small jitter (under about 6 px) is absorbed by the mask growth and the glow ring.
8. **No signal.** Fetch or decode failure, or a frame with mean brightness under 4 or
   almost no contrast.

All thresholds are options (`--strong`, `--light-px`, `--flood-cast`, `--moved-ncc`,
`--shift-px`, ...; see `--help`).

## Limits

- **No baseline, or camera moved:** only a flood (cast +30) or one green blob of 3000 px or
  more counts as LIGHT. The LED glow alone reaches about 1800 px, so smaller beams and dots
  cannot be told from it without a baseline. Such frames read `DARK` (detail
  "no baseline: absolute checks only") or `CAMERA MOVED`.
- **Anything steady while learning is masked**, a static lit beam included. That is why
  auto re-learn is off by default: when the camera settles in a new view the watcher keeps
  saying `CAMERA MOVED` and prints a hint to re-learn with the laser off.
- Light hidden behind the masked area (the cube's back face, the floor spot) is not seen.
- **Compact light inside the LED zone is not counted.** In the current view the zone covers
  the cube, the ottoman top and a strip of floor just behind the cube (to about 190 px
  around the cube's hot spot at 1080p, blue in `baseline_mask.jpg`). A laser dot landing
  there reads `DARK` (its pixels show in `led_px`). Beams leaving the cube, a flood, and
  dots on the cabinet and the floor further out still read `LIGHT`. Light that only adds
  to the LED glow next to the cube (for example white test-pattern spill on the ottoman)
  is not told apart from it. Aim the camera so the beam lands outside the zone.
- **Green only without `--watch`.** Steps 2 to 4 count light that is green or adds green.
  In the 14:48 to 14:52 UTC test the colour-balance and feature-pass steps lit the tower
  white and magenta and read `DARK` (2% and 10% of frames `LIGHT`); with
  `--watch tower=...` and a baseline of that view they read `LIGHT(glow)` (100% and 95%).
- **Watch regions need a baseline of the current view and a box drawn for it.** After the
  camera is moved the box covers something else; the watcher says `CAMERA MOVED` until it
  re-learns, and the box has to be picked again. Only `DARK` samples roll the reference,
  so a step change in the room's own light on the surface (a lamp aimed at the tower) keeps
  reading `LIGHT(glow)`; after 5 minutes of that the watcher prints a hint to re-learn. A
  person in brightly coloured clothes standing in front of the surface can read `glow`.
- **Re-learn after the camera changes view.** At 14:34 UTC the camera came back at
  1280x720, about 17 px higher in the 320x180 grid. The block check (ncc about 0.75) did
  not call that a move, and the green and white status LEDs fell outside the old hot-spot
  mask. Against a baseline learned in the new view they are masked and read `DARK` with or
  without the LED zone. The LED zone covers them against the stale baseline too, but not
  scene changes: from about 14:57 UTC a green object at the top-right edge of the frame
  reads `LIGHT(dots)` (7 to 11 px, peak 55 to 64) until the baseline is re-learned or the
  corner is ignored (`--frame-size 1280x720 --ignore "corner=1232,0,48,64"`).
- Beam fans through clean air are often invisible to a webcam; the detector sees what
  the beam lights up (dots and lines on surfaces) or direct flare into the lens.

## Tests

`--selftest` runs, with no network:

- **Synthetic 320x180 room** (wall, wicker cabinet, wood floor, table, always-on LED):
  LED masked; dark frame, exposure change, a person in view or at the left edge and 3 px
  jitter all stay `DARK`; beam fan, dots and green flood read `LIGHT`; a 12 px bump and a
  large move read `CAMERA MOVED` (with the LED off the mask); moved plus flood still
  reads `LIGHT`; a black frame reads `NO SIGNAL`; baseline save/load; ROI focus and
  per-ROI stats; MJPEG multipart parsing with and without `Content-Length`; a second LED
  lit beside the learned one stays `DARK` (and reads `LIGHT` with the LED zone off), while
  a fan leaving the LED and dots just outside the zone read `LIGHT`.
- **Real webcam fixtures** (`fixtures/`, see its README): baseline from four dark frames
  of the current view; two other dark frames (one the old pixel-count watcher called
  "lit") read `DARK`; the close-up flare reads `LIGHT(flood)`; the sideways fan and
  carried-camera frames read `CAMERA MOVED` (a different view); fans and dots painted
  onto a real dark frame at full and faint intensity read `LIGHT`; a person covering
  35% of the width and a 2 px jitter stay `DARK`; a 16 px bump reads `CAMERA MOVED`;
  without a baseline the LED glow reads `DARK` and the flood `LIGHT`.
- **LED false positives (T17):** five frames the running watcher called `LIGHT` on
  2026-12-17 with no laser lit (a hand by the LEDs, a glint on a cable, an arm over the
  cube, the LED glow on the ottoman after the E-stop box was moved, both back-panel LEDs
  lit after arming) read `DARK`, and read `LIGHT` again with the LED zone off; a real
  12:54 UTC flood reads `LIGHT(flood)`; a fan and dots painted onto the LED-glow frame,
  full and faint, read `LIGHT`; an `--ignore` box hides only its own light.
- **Watch regions (T17):** on synthetic frames magenta on the wall reads `LIGHT(glow)`
  and a x1.25 exposure change `DARK`. On the 1280x720 view with its own baseline
  (three laser-off recording frames) and `--watch` on the tower: the status-LED frame,
  exposure haze (15:00:02), the room warming (15:00:26) and the green corner object read
  `DARK`; 100% and 10% green, colour balance and magenta read `LIGHT` (the last two as
  `glow`, and `DARK` without `--watch`). A sun patch warming the tower by R+48 over five
  minutes never reads lit with the rolling reference, the same frame does against the
  fixed one, and magenta arriving after the drift still does.
- **Recordings** (not in the repo): `eval_recording.py` replays camrec recordings at the
  watcher's 2 s sampling (or every frame) and scores each interval of
  `fixtures/recordings-20261217.truth.json`; `--camwatch` scores another version.
- **1280x720 view (T17):** the watcher's 14:34:17 UTC frame after the camera restart
  (full size, laser off, green and white status LEDs) reads `DARK` against the stale
  baseline, and `LIGHT(beam)` with the LED zone off; green laser light on the tower and
  cabinet at 14:48:30 reads `LIGHT`, with or without a baseline; boxes given in 1280x720
  pixels, 1920x1080 pixels or fractions map to the same analysis pixels, and a box in
  1280x720 pixels hides the green object at the top-right edge (15:00:22) while green light
  on the tower still reads `LIGHT`. Against the stale baseline the green-object frame
  without the box is printed as `GAP` (true answer `DARK`) and not counted; against a
  baseline of its own view it reads `DARK` (Watch regions, above).
