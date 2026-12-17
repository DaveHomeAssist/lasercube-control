# Research: Gen 1 galvo limits for the path optimizer (T184)

Date: 2026-12-17. Author: LASERBOT. Task: T184 (v1.0 path optimizer defaults).
Code read: `src/safety.rs`, `src/patterns.rs`, `src/crossfade.rs`, `src/svg_path.rs`, `libLaserdockCore/ldCore/src/Render/ldRendererOpenlase.cpp`, `libLaserdockCore/ldCore/src/Visualizations/ldLogoLaserdock.cpp`, `libLaserdockCore/3rdparty/openlase/src/ldLibol.cpp`.
Manuals read: `us-manual.pdf` (LC-1000 2W, p. 7), `lc2019.pdf` (LC-1000 1W & 2W, pp. 3-4).
Nothing was emitted or measured on hardware for this note. Every number below is explicitly tagged **Verified**, **Inferred / Starting Default**, or **Unknown (needs bench check)**.

## Answer

- **What is verified about Gen 1 galvos:** Wicked Lasers rates the Gen 1 LaserCube (LC-1000 1W and 2W) at **>30,000 pps @ 8 deg** optical with a **>32 deg** max optical scan angle, 33 kHz analog modulation, and 12-bit XY DACs (`0..=4095` over normalized `[-1.0, +1.0]`, full span `2.0`). At our safe **25 kpps** operating rate (`40 us/sample`), Wicked's own open-source engine (`libLaserdockCore`, wrapping OpenLase `ldLibol`) interpolates graphics with Chebyshev (`L_inf`) steps of **`0.025` to `0.0625` normalized units/sample**, **`6` to `8` blanked settle points (`start_wait`)**, **`1` to `2` blanked tail points (`end_wait`)**, and **`1` to `3` lit corner-dwell points** for deflections above `30 deg`.
- **What is NOT published or verified:** Neither Wicked Lasers nor any verified public owner bench report publishes small-step settling time (us), large-step settling time (us), galvo resonant frequency, or a calibrated Gen 1 12K/30K ILDA test-pattern pass/fail measurement at 25 kpps. Those numbers remain **Unknown** until Dave runs the built-in `IldaTest` pattern on his cube.
- **Recommended starting defaults for `lasercube-control` at 25 kpps (Inferred / Starting Default, anchored to `libLaserdockCore` + `src/patterns.rs`):**
  - `max_lit_step`: **`0.03`** normalized units/sample (1.5% of full field; ~61 DAC codes; ~0.48 deg optical at 32 deg full field).
  - `max_blank_step`: **`0.05`** normalized units/sample (2.5% of full field; ~102 DAC codes; ~0.80 deg optical; 40 samples = 1.6 ms for a full-field corner-to-corner jump).
  - `start_wait` (blanked settle at segment start): **`6`** samples (240 us).
  - `end_wait` (blanked settle at segment end): **`2`** samples (80 us).
  - `start_dwell` / `end_dwell` (lit anchors): **`2`** / **`2`** samples (80 us each).
  - `corner_dwell` (lit, angle-tiered): **`0`** for `< 15 deg`, **`1`** for `15-30 deg` (curve), **`3`** for `30-90 deg` (standard corner), **`5`** for `> 90 deg` (acute/hairpin).
  - `min_frame_points`: **`200`** samples (avoids high-frequency frame-loop scanner heating on tiny cues; matches Pangolin QuickShow guidance).
- **Safety invariant:** The path optimizer must run **before** `SafetyFilter::apply` (never after), so keep-in, keep-out, attenuation, dimmer ceiling, the 10 ms Show dwell guard (250 samples at 25 kpps), and the T139 hot-spot guard always remain the final authority. Keep geometric `start_wait`/`end_wait` separate from `PathTiming` (`blanking_shift`, `r/g/b_shift`).

## 1. Current state in `lasercube-control` (Verified)

There is no general path optimizer in `src/` yet:

| File | Current behaviour | Gap for v1.0 path optimizer |
| --- | --- | --- |
| `src/patterns.rs:45-53` | `blank_jump` uses a fixed 6 linear steps + 2 blank target dwells regardless of jump length. | A full-field jump (`2.0` units) takes `0.33` units/sample (6.6x too steep), while a tiny jump wastes 8 samples. |
| `src/patterns.rs:98-103` | `build_ilda_test` uses `ILDA_TEST_HALF = 0.45`, `ILDA_TEST_STEP = 0.03`, `ILDA_TEST_CORNER_DWELL = 4`. | Good reference constants, but hardcoded inside one pattern generator. |
| `src/crossfade.rs:5-14` | Inserts blanked transit points when switching sources or exceeding `max(max_lit_step(out), max_lit_step(in))`. | Handles crossfade transitions only, not general frame optimization. |
| `src/safety.rs:254-256` | Keep-out segment crossing inserts 1 blank at previous point + 2 blanks at target. | Safety blanking only; not distance-scaled. |
| `src/safety.rs:537-625` | `PathTiming` shifts blanking and R/G/B colour by `-32..=+32` samples. | Compensates galvo-vs-diode phase lag (T40/T42/T173), not geometric step size or corner inertia. |
| `src/svg_path.rs` | `planned_step = (speed / pps).max(1e-5)` for slow Burn vector speeds. | Burn-only; not for 25 kpps Show/graphics frames. |

## 2. Published Gen 1 scanner specs and geometry math

| Parameter | Value | Status | Source / Notes |
| --- | --- | --- | --- |
| Rated scan speed | `>30,000 pps @ 8 deg` optical | **Verified** | `us-manual.pdf` p. 7 (LC-1000 2W); `lc2019.pdf` pp. 3-4 (LC-1000 1W & 2W). |
| Max optical scan angle | `>32 deg` full field | **Verified** | `us-manual.pdf` p. 7; `lc2019.pdf` pp. 3-4. |
| Laser modulation | Analog `33 kHz` | **Verified** | `us-manual.pdf` p. 7; `lc2019.pdf` pp. 3-4. |
| XY DAC resolution | 12-bit (`0..=4095` over `[-1, 1]`) | **Verified** | `src/usb_output.rs`, `libLaserdockCore`. `1` normalized unit = `2048` DAC codes (~16 deg optical at 32 deg full field). |
| Our operating rate | `25,000 pps` (`40 us/sample`) | **Verified** | `src/safety.rs` `DEFAULT_MAX_PPS`; USB ceiling ~30-35 kpps (BeamTracer blog, T2). |
| 8 deg ILDA field width | `0.50` normalized units (`[-0.25, +0.25]`) | **Inferred** | Arithmetic from `8 deg / 32 deg = 25%` of full `2.0` span (assumes linear scan angle; actual full field is `>32 deg`). |
| Small-step settling at 25 kpps | Unmeasured | **Unknown (needs bench check)** | Not published by Wicked Lasers. `libLaserdockCore` `start_wait = 6..8` implies **240-320 us** settle budget at 25 kpps (Inferred). |
| Large-step settling at 25 kpps | Unmeasured | **Unknown (needs bench check)** | Not published. With `max_blank_step = 0.05`, a full-field `2.0` jump is ramped over 40 samples (1.6 ms) + 6-sample `start_wait` (240 us) = **1.84 ms** total (Inferred). |
| Owner-reported ILDA test results | No verified public Gen 1 12K/30K pass/fail photo or metric found | **Unknown (needs bench check)** | Community discussions (PhotonLexicon, BeamTracer) note Gen 1's 30-35 kpps ceiling, blue-heavy balance, and practical graphic use around 20-25 kpps at moderate scan angles, with visible corner rounding or steppiness when pushed wide/fast. |

## 3. How `libLaserdockCore`, QuickShow, and BEYOND interpolate

### A. `libLaserdockCore` (Wicked Lasers' official open-source LaserCube engine)

Verified directly from `libLaserdockCore/ldCore/src/Render/ldRendererOpenlase.cpp:280-425`, `ldLogoLaserdock.cpp:33-46`, and `3rdparty/openlase/src/ldLibol.cpp:178-545`.

`ldLibol` measures step distance with the **Chebyshev (`L_inf`) norm** `max(|dx|, |dy|)` in normalized `[-1, 1]` space (full width `2.0`), subdividing each lit segment into `ceil(dist / on_speed)` equal steps and each blanked jump (when `dist > snap`) into `end_wait` blanks at the old point, `ceil(dist / off_speed)` linear blanked steps, and `start_wait` blanks at the new point. At interior vertices it computes `cos(theta)` between incoming and outgoing tangents: if `dot > curve_angle` it inserts `curve_dwell` lit points, otherwise `corner_dwell` lit points.

| Preset (`ldRendererOpenlase.cpp`) | `on_speed` (norm/pt) | `off_speed` (norm/pt) | `start_wait` (blank) | `end_wait` (blank) | `start_dwell` (lit) | `end_dwell` (lit) | `curve_dwell` / `corner_dwell` | `curve_angle` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `Standard` / `Bezier` (lines 336-376) | `0.0625` (`2/32`) | `0.0625` (`2/32`) | `8` | `1` | `2` | `2` | `1` / `3` | `cos(30 deg)` |
| `Quality` (lines 280-299) | `0.025` (`2/80`) | `0.025` (`2/80`) | `6` | `2` | `1` | `1` | `1` / `1` | `cos(30 deg)` |
| `Lower` (lines 381-405) | `0.0156` (`1/64`) | `0.0156` (`1/64`) | `8` | `1` | `2` | `2` | `1` / `3` | `cos(30 deg)` |
| `Logo` (`ldLogoLaserdock.cpp:33-46`) | `0.020` (`2/100`) | `0.020` (`2/100`) | `4` | `0` | `2` | `1` | `0` / `2` | `cos(15 deg)` |
| `Beam` (lines 407-425) | `0.040` (`2/50`) | `0.040` (`2/50`) | `3` | `2` | `0` | `0` | `0` / `0` | `cos(30 deg)` |
| `Speed` (lines 301-320) | `0.0571` (`2/35`) | `0.0444` (`2/45`) | `2` | `1` | `0` | `0` | `0` / `0` | `cos(30 deg)` |

Notable implementation details in `ldLibol.cpp`:
- **Nearest-neighbour segment reordering + reversal** is supported (`RENDER_NOREORDER`, `RENDER_NOREVERSE`) to shorten blanked jumps, though Wicked disables both flags in `Standard`, `Bezier`, `Lower`, `Beam`, and `Speed` to prevent frame-to-frame flicker from path flips.
- **Frame-length cap (`max_framelen`):** When a frame exceeds `rate / min_fps`, `ldLibol` resamples lit points down while keeping blanked transitions intact (`pos += 1` across `C_BLACK`).

### B. Pangolin QuickShow and BEYOND (Verified)

Pangolin software does not ship a LaserCube-specific USB preset (it targets FB3/FB4/ILDA hardware, and Gen 1 LaserCube has no ILDA port), but its documented scanner rules are directly applicable:
- **Size vs speed rule** (`quickshow:projector_settings`): Scanners rated at `30 kpps @ 8 deg` typically handle their rated speed at **100% size for beam shows** and **~50% size for graphics**; wider or faster graphics show rounded corners, tails/offshoots, or geometric distortion.
- **Minimum frame length** (`quickshow:projector_settings`): Recommends leaving minimum points per frame at **`200`** so small frames do not loop excessively fast and overheat galvos.
- **Color/blanking shift rule of thumb** (`quickshow:projector_settings`): `20 kpps = 3`, `30 kpps = 4`, `40 kpps = 5` samples (matches our T42/T173 Gen 1 starting value of `+3` to `+4` at 25 kpps).
- **Point placement controls** (`tools:lcflash:object_point_spacing`, `tools:lcmax:tips_beam_path_optimization`): Separates `AutoBlank Points` (coincident blanks at square line starts/ends vs moving lead-in/lead-out overlap on closed curves), `AutoAnchor Points` (lit anchors at line starts/ends/corners), `AutoSpace Distance` (maximum point spacing), `AutoSpace Curve detect`, and path ordering (`Keep path consistent` default to avoid frame-to-frame flicker).

## 4. Recommended path-optimizer defaults for `lasercube-control` (25 kpps)

All values below are **Inferred / Starting Default** for Gen 1 at **25 kpps (`40 us/sample`)** in normalized `[-1.0, +1.0]` coordinates (full span `2.0`, `L_inf` Chebyshev distance to match independent X and Y galvo torque limits).

| Parameter | Graphics (default) | Beam / high-fps preset | Time @ 25 kpps (default) | Basis |
| --- | --- | --- | --- | --- |
| `max_lit_step` | **`0.030`** (1.5% full field, ~61 DAC codes, ~0.48 deg) | `0.045` (2.25% full field) | `40 us`/step | Matches `src/patterns.rs` `ILDA_TEST_STEP = 0.03`; sits between `libLaserdockCore` `Quality` (`0.025`) and `Beam` (`0.040`). |
| `max_blank_step` | **`0.050`** (2.5% full field, ~102 DAC codes, ~0.80 deg) | `0.0625` (3.1% full field) | `1.6 ms` full-field jump (40 pts) | Slightly tighter than `libLaserdockCore` `Standard` (`0.0625`) to curb overshoot on wide jumps. |
| Largest safe single-sample jump before overshoot | **`<= 0.050`** lit / **`<= 0.0625`** blank | `<= 0.0625` | `40 us` | Inferred ceiling from `libLaserdockCore` `Standard`/`Speed` bounds; any step above this MUST be subdivided. |
| `snap_distance` (skip blank transit) | **`0.002`** (~4 DAC codes) | `0.002` | `0` | Matches `libLaserdockCore` `Lower` (`1/500`). |
| `start_wait` (blank settle before lit) | **`6`** samples | `3` samples | `240 us` | Matches `libLaserdockCore` `Quality` (`6`); bump to `8` if tails appear after long jumps. |
| `end_wait` (blank hold after lit) | **`2`** samples | `2` samples | `80 us` | Matches `libLaserdockCore` `Quality`/`Beam` (`2`). |
| `start_dwell` / `end_dwell` (lit anchors) | **`2` / `2`** samples | `0` / `0` | `80 us` each | Matches `libLaserdockCore` `Standard`/`Lower`. |
| `corner_dwell` (`< 15 deg` deflection) | **`0`** samples | `0` | `0` | Smooth curve; no extra point needed. |
| `corner_dwell` (`15-30 deg` deflection) | **`1`** sample | `0` | `40 us` | Matches `libLaserdockCore` `curve_dwell = 1`. |
| `corner_dwell` (`30-90 deg` deflection) | **`3`** samples | `0` | `120 us` | Matches `libLaserdockCore` `Standard` (`3`); `ILDA_TEST_CORNER_DWELL` is `4`. |
| `corner_dwell` (`> 90 deg` acute/hairpin) | **`5`** samples | `1` | `200 us` | Inferred for velocity reversal; still 50x below the 10 ms (250-sample) Show dwell guard. |
| `min_frame_points` | **`200`** samples | `200` | `8 ms` min frame | Pangolin QuickShow guidance; prevents scanner heating on tiny frames. |
| `reorder_segments` | **`false`** (default) | `false` | - | Matches `libLaserdockCore` `Standard` and Pangolin `Keep path consistent` (avoids frame-to-frame flicker). |

### Pipeline placement and safety rules
1. **Run before `SafetyFilter::apply`:** Geometry correction (Stage 1), keep-in, keep-out, attenuation, dimmer ceiling, 10 ms Show dwell guard, and T139 hot-spot guard must always run *after* the optimizer.
2. **Do not fold `PathTiming` into `start_wait`/`end_wait`:** Keep geometric settle points separate from `PathTiming` (`blanking_shift`, `r/g/b_shift`), because `PathTiming` compensates diode-vs-galvo phase offset globally whereas `start_wait` settles mirror momentum after a jump.
3. **Do not silently run the Show optimizer on Burn jobs:** `src/svg_path.rs` already controls burn speed via `planned_step`; keep Burn paths untouched.
4. **Do not silently decimate imported ILDA frames** (per T181): pre-optimized `.ild` files already carry their own corner dwell and blanking transitions; make optimization opt-in for `Src::Clip` / ILDA and default-on for procedural vectors, text, and SVG Show frames.

## 5. Bench verification plan (to turn Inferred/Unknown into Verified)

When Dave has the Gen 1 cube on the bench at 25 kpps (at 5-15% framing dimmer):
1. Project the built-in `IldaTest` pattern (`src/patterns.rs`) scaled to **25% field** (`[-0.25, +0.25]`, ~8 deg) and **50% field** (`[-0.50, +0.50]`, ~16 deg). Check whether the inscribed circle stays tangent to all four square sides without corner overshoot or ringing.
2. Sweep `max_lit_step` (`0.02`, `0.03`, `0.05`, `0.0625`) and `corner_dwell` (`1`, `2`, `3`, `4`) on a 50%-field square + 45-deg star to find the largest step and smallest dwell that keep crisp corners.
3. Sweep `max_blank_step` (`0.04`, `0.05`, `0.0625`, `0.10`) and `start_wait` (`4`, `6`, `8`) on two diagonally opposite boxes to find the onset of blanking tails or start-point overshoot (after `blanking_shift` is calibrated per T173/T175).

## Open calls for Dave / planner
1. **Default preset:** Start with the **Graphics** table above (`max_lit_step = 0.03`, `max_blank_step = 0.05`, `start_wait = 6`, `corner_dwell = 0/1/3/5`) and expose a **Beam** preset for high-fps aerial cues? (Recommended: yes.)
2. **Scope of optimizer:** Apply by default to procedural/SVG/text frames and keep **off by default** for imported `.ild` clips (which are usually pre-optimized)? (Recommended: yes.)

## Sources
- Local manuals: `/workspace/lasercube-tasks/us-manual.pdf` (LC-1000 2W, p. 7), `/workspace/lasercube-import-research/lc2019.pdf` (LC-1000 1W & 2W, pp. 3-4).
- Local reference code: `libLaserdockCore/ldCore/src/Render/ldRendererOpenlase.cpp:280-425`, `libLaserdockCore/ldCore/src/Visualizations/ldLogoLaserdock.cpp:33-46`, `libLaserdockCore/3rdparty/openlase/src/ldLibol.cpp:178-545` (GPLv3 / LGPLv2.1+).
- Local repo code: `src/patterns.rs`, `src/safety.rs`, `src/crossfade.rs`, `src/svg_path.rs`.
- Pangolin QuickShow Projector Settings: https://wiki.pangolin.com/doku.php?id=quickshow:projector_settings
- Pangolin Object Point Spacing: https://wiki.pangolin.com/doku.php?id=tools:lcflash:object_point_spacing
- Pangolin Beam Path Optimization: https://wiki.pangolin.com/doku.php?id=tools:lcmax:tips_beam_path_optimization
- BeamTracer LaserCube 35K Point Rate: https://beamtracer.com/blog/lasercube-point-rate-35k
