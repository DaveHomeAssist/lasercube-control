# Research: Calibration wizard geometry correction and keep-out mask ordering (T177)

Date: 2026-12-17. Author: LASERBOT. Task: T177 (v1.0 calibration wizard).
Hardware in scope: LaserCube 1.2W Gen 1 USB (AT-25K galvos, ~40 to 60 deg max optical scan angle, 25 kpps default cap).
Code read: `src/safety.rs` (existing T77 `Keystone` Heckbert projective homography, `KEYSTONE_MIN_AREA = 0.05`, keep-in, T128 keep-out point+segment crossing, T98 attenuation zones, T139 hot-spot guard, T40 `path_timing` + post-shift dwell guard), `src/ui/index.html` (`ksEdit`). External docs checked on 2026-12-17: Pangolin BEYOND Projection Zones wiki, Pangolin QuickShow Projection Zones wiki, LaserOS Academy (`laseros-basics`) and Ultra MK2/Pro manual. Nothing was run on hardware for this note.

## Answer

1. **Transform order (safety invariant):** All geometry correction (affine scale/offset/flip, pincushion/barrel bow, 4-corner keystone homography, and optional wide-angle galvo flat-field compensation) **MUST run BEFORE** keep-in clamping, keep-out blanking masks, attenuation zones, dwell/hot-spot guards, and blanking/colour timing shifts. `src/safety.rs` already enforces this for `Keystone` (Stage 1b before Stages 2 to 6); any new bow or flat-field stages must stay inside Stage 1 so no warp can ever push a lit point or segment back into a forbidden zone or outside the keep-in box.
2. **Recommended v1.0 geometry model:** Keep the existing **4-corner projective homography** (`Keystone` in `src/safety.rs`), and add two bounded, low-cost stages:
   - **Pincushion / barrel bow:** `bow_x`, `bow_y` in `[-0.25, +0.25]` (default `0.0`, negative values cancel galvo pincushion).
   - **Optional wide-angle flat-field inverse:** single physical parameter `flat_field_half_angle_deg` in `[0.0, 35.0]` (default `0.0` = off; typical Gen 1 value `20` to `25` deg for wide wall projection), using exact `atan` / `sec` optical inversion.
   - Defer multi-point free-form mesh (`3x3` / `5x5`) to v2.0.
3. **Effort:** **~1.0 to 1.5 agent-days** to add `bow_x/y` and `flat_field_half_angle_deg` to `SafetyConfig` + `src/safety.rs`, expose sliders in the calibration wizard UI, and add unit/property tests.

## 1. Exact transform order and why geometry MUST precede keep-out masks

### Recommended pipeline order in `src/safety.rs`

| Stage | Operation | Coordinate space | Already in `src/safety.rs`? |
|---|---|---|---|
| **1a** | Affine: `scale_x/y`, `offset_x/y`, `flip_x/y` (optional `rotate_deg`) | Cue -> warped cue | Yes (except optional rotate) |
| **1b** | **Pincushion / barrel bow** (`bow_x`, `bow_y` in `[-0.25, +0.25]`) | Cue square | **New (v1.0)** |
| **1c** | **Corner-pin / keystone** (3x3 Heckbert projective homography) | Warped cue -> DAC | Yes (T77 `keystone_warp`) |
| **1d** | **Wide-angle flat-field inverse** (`atan` / `sec`, `0..=35 deg`) + clamp `[-1, 1]` | Physical wall -> DAC angle | **New (v1.0, optional)** |
| **2** | **Keep-in safety zone** (`x_min..=x_max`, `y_min..=y_max`; clip & blank) | DAC output space | Yes |
| **3** | **Keep-out blanking masks** (point-in-rect AND `segment_crosses_interior`) | DAC output space | Yes (T128) |
| **4** | Master dimmer -> 4b Color Balance -> 4c **Beam attenuation zones** | DAC output space | Yes (T98) |
| **5** | **Static-beam dwell guard** + 5b **Multi-point hot-spot guard** | DAC output space | Yes (T139) |
| **6** | **Blanking/colour timing shift** (`path_timing`) + post-shift dwell/hot-spot guard | DAC output space | Yes (T40) |

### Why geometry correction MUST NOT run after keep-out masks

Keep-in boxes, keep-out masks (audience, camera lens, mirrors, exit signs), and attenuation zones represent **physical regions of the room** defined in DAC scanner coordinates `[-1, 1]^2`. Geometry correction warps *artistic content* to look rectangular on an angled or curved wall. If geometry ran *after* keep-out masks:
1. **Mask breach:** A lit point safely outside a keep-out rectangle before warping could be pushed *inside* the forbidden zone by keystone, bow, or scale.
2. **Segment-crossing bypass:** A lit segment that cleared a keep-out mask in cue space could be bent or shifted across the mask interior after `segment_crosses_interior` already passed it.
3. **Keep-in escape:** Warping after keep-in clamping could push lit beams outside `[x_min, x_max] x [y_min, y_max]`.
4. **Dwell-guard compression:** Severe corner-pin compression shrinks point spacing; running dwell/hot-spot checks *after* geometry guarantees the guard measures actual physical beam motion on the wall.

With geometry in Stage 1 and safety zones in Stages 2 to 6, **an operator can drag keystone corners or bow sliders live during calibration without ever weakening or moving a keep-out mask.**

## 2. Geometry correction mathematics and parameter ranges

### A. Keystone / 4-corner pin (projective homography, 8 DoF)
- **Already implemented in `src/safety.rs` (`Keystone`, `keystone_warp`).**
- Maps normalized cue coordinates `u = (x + 1) / 2`, `v = (y + 1) / 2` in `[0, 1]^2` to four target corners `(tl, tr, br, bl)` in `[-1, 1]^2` via Paul Heckbert's closed-form 3x3 projective homography `[a, b, c, d, e, f, g, h]`:
  - `w = g*u + h*v + 1`
  - `x' = (a*u + b*v + c) / w`, `y' = (d*u + e*v + f) / w`
- **Why projective homography (not bilinear):** A projective homography preserves **straight lines** across the entire interior of the frame (straight laser beams and box edges stay straight on an angled wall). Bilinear corner interpolation curves interior straight lines whenever opposite edges are non-parallel.
- **Safety validation (already in `Keystone::sanitized`):** Clamps corners to `[-1, 1]`, rejects non-finite coordinates, enforces uniform cross-product sign across all 4 vertices (rejects concave and bow-tie/self-intersecting quads), rejects area `< KEYSTONE_MIN_AREA` (`0.05` of full `4.0` frame), and guards `det.abs() < 1e-9` and `w.abs() < 1e-6`.

### B. Pincushion / barrel bow (2 parameters)
- **Why it happens:** Even on a flat perpendicular wall, an X/Y galvo scanner deflects the beam linearly in *angle* rather than wall distance, creating outward corner pull (pincushion). Curved projection surfaces or tilted mirrors add asymmetric horizontal/vertical bow.
- **Model (applied in Stage 1b on `x, y` in `[-1, 1]`):**
  - `x' = x * (1.0 + bow_x * y * y)`
  - `y' = y * (1.0 + bow_y * x * x)`
- **Range and sign:** `bow_x, bow_y` clamped to **`[-0.25, +0.25]`** (default `0.0`). Negative values pull corners inward (correcting pincushion); positive values push corners outward (correcting barrel).
- **Invertibility & safety:** Because `y^2 <= 1` and `x^2 <= 1`, clamping `|bow| <= 0.25` guarantees the scale factor stays in `[0.75, 1.25]`: strictly positive, smooth, finite, and impossible to fold over or invert.
- **Optional normalization:** Divide by `1.0 + max(0.0, bow)` only if desired to keep positive-bow corners inside `[-1, 1]`; otherwise Stage 1d clamp + Stage 2 keep-in safely bounds output.

### C. Wide-angle galvo flat-field compensation (optical `atan` / `sec` model)
- **Physics:** A 2-axis galvo projecting onto a flat perpendicular wall at distance `D` maps scanner angles `(theta_x, theta_y)` to wall positions:
  - `X = D * tan(theta_x)`
  - `Y = sqrt(D^2 + X^2) * tan(theta_y) = D * sec(theta_x) * tan(theta_y)`
  (Mirror separation `d_m` of ~8 to 15 mm is < 1% of typical throw distances `D >= 2 m` and is negligible compared to the `sec(theta_x)` term.)
- **Magnitude on Gen 1 USB (~40 to 60 deg full optical scan angle, i.e., `+/- 20` to `+/- 30` deg half-angle):**
  - At `+/- 20 deg` half-angle: `sec(20 deg) = 1.064` (**6.4% corner pincushion**), `tan(20 deg) / 0.3491 rad = 1.042` (**4.2% edge stretch**).
  - At `+/- 25 deg` half-angle: `sec(25 deg) = 1.103` (**10.3% corner pincushion**), `tan(25 deg) / 0.4363 rad = 1.069` (**6.9% edge stretch**).
  - At `+/- 30 deg` half-angle: `sec(30 deg) = 1.155` (**15.5% corner pincushion**), `tan(30 deg) / 0.5236 rad = 1.103` (**10.3% edge stretch**).
- **Exact inverse (Stage 1d, 1 parameter: `flat_field_half_angle_deg` in `[0.0, 35.0]`, default `0.0` = off):**
  - Let `alpha = flat_field_half_angle_deg.to_radians()` and `T = alpha.tan()`.
  - Given normalized wall-plane point `(x, y)` in `[-1, 1]^2`:
    - `x_out = (x * T).atan() / alpha`
    - `y_out = (y * T / (1.0 + (x * T) * (x * T)).sqrt()).atan() / alpha`
  - **Properties:** Automatically cancels both `tan(theta)` edge stretch and `sec(theta_x)` corner pincushion with a single physically meaningful slider; maps `[-1, 1]^2` strictly into `[-1, 1]^2` (no clipping loss at edges); costs ~15 ns/point (< 0.4% of 1 CPU core at 25 kpps, est.).
  - **Axis note:** Verify on bench which Gen 1 mirror is primary (closest to the laser diode) vs secondary (closest to output aperture); if Y is primary and X is secondary, swap `x` and `y` in the `sqrt(1 + ...)` denominator (a 1-bit constant once verified on Nick's cube).

## 3. How BEYOND, QuickShow and LaserOS expose geometric correction

| Software | Where it lives | Exposed geometry controls | Ranges (verified vs unverified) | Safety zone relationship | Source |
|---|---|---|---|---|---|
| **Pangolin BEYOND** | Projection Zones -> Geometric Correction tab (plus Projector Settings global Size/Pos) | **Universal Geometric Correction** (sliders + mouse drag for size, position, rotation, keystone, pincushion/bow, linearity) **plus Free-form Mesh** (`1x1`, `3x3`, `5x5`, `9x9` grids; wiki recommends starting `1x1` -> `3x3` -> `5x5`) | Exact numeric slider min/max bounds are not tabulated in the public wiki (unverified); mesh grid presets `1x1`, `3x3`, `5x5`, `9x9` verified | Separate **64x64 Beam Attenuation Map (BAM)** (0 to 100% per cell) on the Projection Zone | Pangolin Wiki `beyond:projection_zones-new`, `beyond:projector_settings-new` |
| **Pangolin QuickShow** | Projection Zones (up to 30 zones) -> Geometric Correction tab | **Universal Geometric Correction** (sliders + mouse drag) **plus Auto Mesh** (added in QS 5.2 for off-axis projection) | Exact numeric slider bounds not tabulated in public wiki (unverified) | Separate **64x64 Beam Attenuation Map (BAM)** (0 to 100% per cell) per zone | Pangolin Wiki `quickshow:projection_zones` |
| **LaserOS** (v0.18+) | Settings -> Projector Setup -> **Image** | **Zoom X/Y** (with Lock Zoom X-Y), **Position X/Y**, **Rotate**, **Flip X/Y**, **Keystone corners**, plus **Square** test pattern. No pincushion/bow or multi-point mesh exposed | Verified from Ultra MK2/Pro manual: **Zoom 10% to 100%**, **Rotation up to +/- 90 deg** (exact keystone/position numeric ranges unverified) | Separate **Safety Zones** page (keep-within green, keep-out red; red takes priority on overlap) | LaserOS Wiki `academy/laseros-basics/`, `docs/guides/ultra-mk2-pro-manual/` |

**Takeaway for `lasercube-control`:** Exposing **Affine (size/pos/flip) + 4-corner Keystone + X/Y Pincushion Bow + optional Flat-Field angle** covers 100% of LaserOS's geometry features plus the pincushion/wide-angle controls that BEYOND/QuickShow operators rely on for wall graphics, without the UI complexity of a `5x5`/`9x9` free-form mesh.

## 4. Test plan

### Automated unit & property tests in `src/safety.rs` (no hardware required)
1. **Identity & finite-value checks:**
   - `bow = (0, 0)`, `flat_field_half_angle_deg = 0`, `keystone = None` produce bit-identical output to today's filter.
   - NaN/Inf inputs for `bow_x`, `bow_y`, `flat_field_half_angle_deg` sanitize to `0.0`; out-of-range values clamp to `[-0.25, +0.25]` and `[0.0, 35.0]`.
2. **Geometric accuracy tests:**
   - **Homography collinearity:** 20 sample points on an interior line segment remain collinear (< `1e-5` cross-product error) under arbitrary valid convex `Keystone` quads.
   - **Pincushion direction & monotonicity:** `bow_y = -0.10` pulls corners `(+/-1, +/-1)` inward in Y by 10% while leaving `(0, +/-1)` unchanged; Jacobian determinant stays strictly positive on a 21x21 grid across `[-0.25, +0.25]`.
   - **Flat-field inverse:** Passing synthetic flat-wall grid points through Stage 1d (`alpha = 25 deg`) and then applying the optical forward model `X = tan(theta_x) / tan(alpha)`, `Y = sec(theta_x) * tan(theta_y) / tan(alpha)` recovers the original flat grid to `< 1e-5` max error.
3. **Safety-order invariant tests (must all pass before merge):**
   - **Keep-out breach attempt:** Configure a `keep_out_mask` at `[0.2, 0.5] x [0.2, 0.5]`, feed lit points outside that box in cue space, and apply aggressive keystone + bow + flat-field that warps those points *into* and *across* the mask. Assert 0 lit output points inside the mask and 0 lit segments crossing the mask interior.
   - **Keep-in breach attempt:** Configure `x_min = -0.6, x_max = 0.6`, apply positive `bow = +0.25` and `scale = 1.2`. Assert every lit output point lies strictly within `[-0.6, 0.6]`.
   - **Dwell-guard compression attempt:** Compress a moving scan line via a small `Keystone` quad (area `0.06`) so warped step sizes fall below `dwell_radius`. Assert the static-beam dwell guard blanks output after `max_dwell_pts`.
   - **Timing-shift interaction:** Combine geometry warp + keep-out mask + `path_timing` shift `+4`. Assert no shifted lit sample leaks into the blocked keep-out region or exceeds post-shift dwell limits.

### Bench verification on Nick's PC (low framing dimmer, 5% to 15%)
1. **Primary-axis check:** Project a full-width square at ~2 m throw with `bow = 0, flat_field = 0`. Observe via the 720p webcam whether top/bottom edges bow more (X is primary) or left/right edges bow more (Y is primary); confirm Stage 1d's `sec()` axis matches Gen 1 hardware.
2. **Angled-wall alignment:** Tilt the cube ~15 to 20 deg off-axis, drag the 4 keystone corners to square the box, then dial `flat_field_half_angle_deg` (~20 to 25 deg) or `bow` until grid edges are straight in the camera preview.
3. **Live mask hold check:** Place a keep-out mask over a marked target (or the webcam) and drag keystone corners across it while armed at framing dimmer; confirm the masked region stays completely dark at all times.

## 5. Open calls for Dave

1. **Expose both `bow_x/y` AND `flat_field_half_angle_deg` in v1.0, or just `flat_field_half_angle_deg` + `Keystone`?** Keeping both gives exact optical flat-field compensation (1 slider) plus manual asymmetric bow trim (2 sliders) at ~30 lines of code.
2. **Add `rotate_deg` (`-180..=+180`) to Stage 1a now?** Easy addition alongside `scale/offset/flip` and matches LaserOS's Image Setup, useful when the cube sits on a tilted mount.
3. **Defer `3x3`/`5x5` free-form mesh to v2.0?** Recommended for v1.0 simplicity; 4-corner homography + bow/flat-field covers flat walls and screens.

## Sources

- Repo code: `src/safety.rs` (lines 424-535 `Keystone` / `keystone_warp`, lines 1120-1335 safety filter pipeline and `path_timing` post-shift guard), `src/ui/index.html` (`ksEdit`).
- Pangolin Wiki, *BEYOND Projection Zones* (Universal Geometric Correction, Free-form Mesh `1x1`/`3x3`/`5x5`/`9x9`, 64x64 BAM): https://wiki.pangolin.com/doku.php?id=beyond:projection_zones-new
- Pangolin Wiki, *QuickShow Projection Zones* (30 zones, Geometric Correction, QS 5.2 Auto Mesh, 64x64 BAM): https://wiki.pangolin.com/doku.php?id=quickshow:projection_zones
- LaserOS Academy, *LaserOS basics - Fit the picture to your wall* (Zoom X/Y, Position X/Y, Rotate, Flip X/Y, Keystone corners, Safety Zones): https://wiki.laseros.com/academy/laseros-basics/
- LaserOS Wiki, *LaserCube Ultra MK2 & Pro Manual* (Image Setup ranges: Zoom 10-100%, Rotation +/-90 deg): https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/
