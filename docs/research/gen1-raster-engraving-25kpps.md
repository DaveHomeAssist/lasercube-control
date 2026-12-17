# Research: raster engraving on the Gen 1 1.2W LaserCube at 25 kpps (T150)

Date: 2026-12-17. Author: LASERBOT. Task: T150 (research input for CLOUD's T148 raster engraving planner, ROADMAP section 4).
Code read: `src/burn.rs` (`BurnConfig`, clamps), `src/svg_path.rs` (`planned_step`, `planned_speed`), `src/safety.rs` (stall guard `BURN_STALL_FACTOR`, T139 hot-spot guard, `DEFAULT_MAX_PPS`), TASKS.md T22 / T148. Builds on `docs/research/gen1-burn-material-recipes.md` (T104) and `docs/research/gen1-blanking-and-colour-shift.md` (T42). Nothing was burned, emitted or measured for this note.

**Every recipe number here is UNTESTED.** Physical values (mm, mm/s) rest on two estimates from T104 that nobody has measured yet: a focused spot of about **0.25 mm** with the 25 cm burn lens, and about **60 mm per field unit** at 25 cm. Everything else is arithmetic on those two numbers plus documented code constants.

## Answer

- **At burn speeds, scanner overshoot and laser on/off latency do not matter; time, the speed floor and the guards do.** Wood and leather want about 1 to 6 mm/s (T104). At 2 mm/s, a 160 µs lag (T42's 4-point Wicked offset at 25 kpps, used here as a stand-in for galvo lag) moves an edge by **0.3 µm**, and the 33 kHz analog modulation (about 10 µs rise) by 0.02 µm. One DAC code is about **29 µm** and the spot about **250 µm**. Bidirectional combing, which LightBurn fixes with its Scanning Offset table on fast gantries, is invisible here.
- **The real blockers for T148 are:**
  1. **T22 speed floor.** Today `planned_speed` never goes below **0.25 units/s at 25 kpps (about 15 mm/s)**, which is 3 to 15 times too fast for wood, leather and acrylic. A raster planner that honours the floor will run but probably not mark those materials (estimate).
  2. **Job length.** Raster time is about area / (speed x line spacing). At 2 mm/s and 0.2 mm spacing that is **0.4 mm2/s**, so the 300 s `max_job_secs` cap covers about **11 x 11 mm** of solid fill per pass. A 30 x 30 mm photo is about 37 minutes.
  3. **Guards on very narrow images.** Rows shorter than about 2 mm at 2 mm/s keep the beam inside the stall-guard radius and fewer than 4 hot-spot cells, so the guards (correctly) blank them. The planner should refuse images narrower than about 3 mm in the scan direction rather than let the guard cut the job.
- **Recommended default recipe shape:** blue 445 nm only, **line spacing 7 DAC codes (about 0.205 mm, 124 DPI)**, **unidirectional** scanning with a fast blanked flyback (costs under 1 ms per row on a galvo, and gives every row end the same cooling time), **Jarvis** dither for photos and **Threshold** for logos and text, binary full-power pixels (no analog grayscale), white runs skipped with blanked jumps.
- **Why dither and not analog grayscale:** the Gen 1 diodes have no published emission threshold (T32 left the `min` floors at 0 until measured), and charring is itself a threshold process, so a linear power ramp gives a few sudden steps instead of a gradient. Binary dots at one calibrated power only need one number per material to be right. LightBurn says the same for diodes: grayscale "can provide great shading but is harder to get right than plain dithering".

## 1. Geometry: line spacing, DPI and DAC resolution

| Item | Value | Basis |
|---|---|---|
| Field | -1..1 field units (2 units wide) | code |
| mm per unit at 25 cm | about 60 (field about 125 mm wide) | T104 estimate, **measure first** |
| Gen 1 USB XY resolution | 12-bit, 0..4095 | T118 point-format table |
| One DAC code | 2 / 4095 = 4.88e-4 units, about **0.029 mm** | arithmetic on the two lines above |
| Focused spot | about **0.25 mm** (250 mm x 1 mrad) | T104 estimate, **measure first** |
| LightBurn rule for line interval | lines that "just touch, without overlapping"; try 120 to 300 DPI (0.08 to 0.2 mm) | LightBurn Image Mode and Perfect Image Engraving pages |
| DPI | 25.4 / line interval (mm) | LightBurn Image Mode |

Spacing in DAC codes (estimates at 60 mm/unit):

| Codes | Field units | mm | DPI | Use |
|---|---|---|---|---|
| 5 | 0.00244 | 0.146 | 174 | dense, darker, 40% slower than 7 |
| **7** | **0.00342** | **0.205** | **124** | **default; slightly under the 0.25 mm spot so lines touch** |
| 9 | 0.00440 | 0.264 | 96 | fast, may leave gaps |

Recommendations for T148:

1. **Snap line spacing to a whole number of DAC codes.** 0.2 mm is 6.8 codes; a non-integer spacing alternates 6 and 7 codes between rows and shows as banding. Store spacing in codes, show mm and DPI beside it.
2. **Square pixels.** Resample the PNG so one pixel is spacing x spacing (7 x 7 codes by default). A 64 x 64 image at 7 codes is 0.219 units, about 13 mm square (estimate).
3. **Dot gain.** A 0.25 mm spot on a 0.205 mm grid overlaps by about 20%, so dithered images come out darker than the source. Offer a brightness/gamma pre-adjust (LightBurn's "Dot Width Correction" does the same job, always smaller than the line interval).
4. **The `hatch_spacing` clamp (0.002 to 0.2 units, T106) already covers 5 to 9 codes**, so the raster planner can reuse it.

## 2. Speed at 25 kpps: how a galvo scans at 1 to 6 mm/s

At 25 kpps one sample is 40 µs. Linear speed = step per sample x pps. With 12-bit XY the beam can only sit on whole DAC codes, so slow raster is really **step one code, hold N samples**:

```
hold_samples_per_code = round(code_mm / v_mm_s * pps)        // code_mm about 0.029 at 60 mm/unit
v_actual              = code_mm * pps / hold_samples_per_code
pixel_time_s          = codes_per_pixel * hold_samples_per_code / pps
```

| Speed (mm/s) | Units/s (est.) | Hold samples per code at 25 kpps | Time per 0.205 mm pixel | Under today's 0.25 units/s floor? |
|---|---|---|---|---|
| 1 | 0.017 | 732 | 205 ms | yes, 15x too slow for it |
| 2 | 0.033 | 366 | 102 ms | yes |
| 3 | 0.050 | 244 | 68 ms | yes |
| 6 | 0.100 | 122 | 34 ms | yes |
| 15 | 0.250 (the floor) | 49 | 14 ms | at the floor |
| 30 | 0.500 | 24 | 7 ms | no |

Notes:

- **Step-and-hold is fine for burning.** The 29 µm step is about 1/8 of the spot, so the dose along a row is even. SCANLAB's guidance that the output period should be at most 20% of the scanner tracking error is about smooth vector marking at speed; at a 15 to 200 ms hold per code the galvo simply settles on each code. The `1e-5` units-per-sample step floor in `planned_step` is already 1/49 of a DAC code, so it limits **speed**, not resolution.
- **Planned time is exact.** Because every sample is planned, `planned_secs = total_samples / pps`, which makes T148's "planned time within 5% of the estimate" check easy (the only error is the USB buffer and chunk rounding).
- **T22 is the gate.** Wood (1 to 3 mm/s) and leather (2 to 6 mm/s) sit 3 to 15 times under the floor. Options, unchanged from T104: Burn-only lower pps (5 kpps floor = 0.05 units/s, about 3 mm/s; `MIN_PPS` 1 kpps floor = 0.01 units/s, about 0.6 mm/s), or a lower step floor for planned Burn jobs only. Raster does not need anything finer than one code per hold, so lowering the floor for planned Burn jobs is the smaller change. Whatever Dave decides, the raster planner must call the same `planned_speed` so the stall guard and the time estimate agree.

## 3. Dither vs analog grayscale

| Mode | What it does | Use on the Gen 1 | Source |
|---|---|---|---|
| Threshold | on if darker than a cut level | **default for logos, text, line art** | LightBurn: only for images that are black/white already |
| Floyd-Steinberg | error diffusion to 4 neighbours (7, 3, 5, 1 /16) | fine, already in T148 | Wikipedia "Dither" / error diffusion |
| **Jarvis, Judice, Ninke** | error diffusion over 12 neighbours (/48), smoother midtones | **default for photos** (add after FS, same loop) | LightBurn: "generally the best choice for smooth-shaded or photo images" |
| Stucki | 12 neighbours (/42), a bit faster than Jarvis | optional | LightBurn |
| Atkinson | spreads only 6/8 of the error, keeps detail, loses very light and dark | optional, for high-contrast art | LightBurn |
| Ordered (Bayer) | regular grid pattern | optional, shows bidirectional offset clearly, good test pattern | LightBurn Perfect Image Engraving |
| Grayscale (analog power) | power follows pixel value | **not until a power ramp is measured** | LightBurn: "harder to get right than plain dithering" |

Why binary wins on this cube:

1. **Unknown diode threshold.** The 445 nm diode emits nothing below an unmeasured drive level and is not linear above it (T32: no published per-diode thresholds; color balance `min` floors left at 0). An analog ramp therefore wastes the bottom of the range and compresses the top.
2. **Charring is a threshold too.** Wood and leather either reach charring temperature or they do not, so even a linear power ramp gives a few visible steps.
3. **One number to calibrate.** Binary pixels at the material's calibrated power and speed only need the T104 grid result; analog needs a full response curve per material and batch.
4. **Dimmer interaction.** Binary pixels are "full" lit samples, so they stay under the master dimmer and spectrum exactly like vector Burn (blue 445 nm channel only, gain at most the dimmer ceiling).

Implementation hints: convert to linear-light grayscale, apply the dot-gain pre-adjust, then dither with **serpentine error propagation** (alternate the diffusion direction per row) to avoid directional "worm" artifacts. Dither in pixel space before mapping pixels to codes, so the result does not depend on scan direction.

## 4. Overshoot, turnarounds and on/off latency

What the reference tools do:

- **Gantry (GCode/DSP) lasers** add **overscan**: extra unlit travel past each row end so the head is at constant speed while firing. Without it, row edges burn darker (LightBurn Overscanning). Distance is a percentage of speed.
- **Galvo lasers in LightBurn do not use overscan**; they use delay settings (laser on/off, jump, mark, polygon delays). SCANLAB's starting values are laser-on delay 60%, laser-off delay 120%, jump delay 200% of the scanner tracking error.
- **Bidirectional offset**: LightBurn's Scanning Offset Adjustment corrects alternate rows that land shifted because firing lags motion; its example is a 1 ms delay giving 0.1 mm at 100 mm/s.

What that means at our speeds (lag 160 µs used as a stand-in; Gen 1 galvo tracking error is not published):

| Effect | Formula | 2 mm/s | 6 mm/s | 30 mm/s |
|---|---|---|---|---|
| Edge shift from lag or colour shift | v x 160 µs | 0.3 µm | 1.0 µm | 4.8 µm |
| Bidirectional comb (two directions) | 2 x v x 160 µs | 0.6 µm | 1.9 µm | 9.6 µm |
| Diode rise (33 kHz analog, about 10 µs) | v x 10 µs | 0.02 µm | 0.06 µm | 0.3 µm |
| Compare: one DAC code / spot | | 29 µm / 250 µm | same | same |

So at burn speeds:

1. **Overscan is a cushion, not an accelerator.** Use a blanked lead-in and lead-out of **max(1 code, v x 4 x 160 µs)**, which is 1 code (about 0.03 mm) at every speed in the recipe table. It satisfies T148's "no lit sample in overscan" check without costing time.
2. **Settle after each row change.** After the blanked jump to the next row start, hold blank for **6 samples** (240 µs at 25 kpps, the LaserOS Quality `start_wait` from T42) before the first lit sample. Before leaving a row, hold blank at the last lit point for **2 samples** (Quality `end_wait`). These match the T40 "Gen 1 LaserOS Quality" preset; if T40's colour shift is +N, keep the settle at least N so the lagging colour lands on a parked beam.
3. **Unidirectional by default.** The flyback is a blanked jump of at most the image width; at Wicked's 80 points per full-scale jump that is under 0.6 ms for a 13 mm image, against 6 to 7 s per row at 2 mm/s. Unidirectional costs well under 0.1% of job time and gives every row end the same cooling time. **Serpentine (bidirectional)** keeps the rows' end points close in time, so heat from the row just burned meets the start of the next one and row ends can char darker (thermal, not kinematic, same symptom as LightBurn's missing-overscan case). Keep serpentine as an option for speed-insensitive materials, and test both in the calibration session.
4. **Skip white.** Trim leading and trailing white per row, skip all-white rows, and cross interior white runs of **at least 10 pixels (about 2 mm)** with a blanked jump plus the same settle hold. Shorter white runs are scanned blank at burn speed so the row timing stays simple.
5. **Do not re-time pixels for lag.** At these speeds a lag correction would be sub-micron; apply T40's global shift only, the same as vector output.

## 5. Interaction with the existing safety guards

| Guard | Rule today | Raster consequence |
|---|---|---|
| Stall guard (Burn) | blanks after the beam stays within `dwell_radius` (0.015 units, about 0.9 mm) for more than 1.5 x the planned crossing time | holding one code for 15 to 200 ms is fine only if the guard is fed the raster's real planned speed; rows narrower than about 0.03 units (1.8 mm) never leave the radius and are blanked |
| Hot-spot guard (T139) | lit run inside fewer than 4 cells of radius 0.005 for longer than 1.5 x the time to travel `HOTSPOT_BURN_SPAN` (0.04 units) | the next row starts 1 pitch (0.0034 units) from the previous one, inside the same cell, but seconds later after crossing many cells, so a normal image is fine; rows under about 3 cells (0.03 units) trip it |
| Job limit (T108) | refuse a job longer than `max_job_secs` (clamped 5 to 300 s) | at 2 mm/s only about 11 x 11 mm of solid fill fits in 300 s |
| Framing (T64) | lit framing outline required before Start Burn | frame the image bounding box including lead-in/out |

Planner guardrails to add: refuse images under **0.05 units (about 3 mm)** in the scan direction, refuse jobs whose exact planned time exceeds `max_job_secs` (show the time and suggest a smaller size, larger spacing or more speed), and keep every row inside keep-in and outside keep-out, checked on the planned samples, not the bitmap.

## 6. Default recipes (all UNTESTED; speeds from T104)

Blue 445 nm only, at focus with the 25 cm burn lens, line spacing 7 codes (about 0.205 mm), unidirectional, 1-code lead-in/out, settle 6 / 2 samples.

| Material | Raster speed grid (mm/s) | Default speed | Image mode | Passes | Cooldown | Max image at 300 s (solid fill, est.) | Status |
|---|---|---|---|---|---|---|---|
| Pale hardwood / plywood (basswood, birch) | 1, 2, 3 | 2 | Jarvis (photos), Threshold (art) | 1 | 3 s | about 11 x 11 mm | UNTESTED; blocked by T22 |
| Veg-tan leather, undyed or light | 2, 4, 6 | 4 | Jarvis or Threshold | 1 | 5 to 10 s | about 16 x 16 mm | UNTESTED; blocked by T22 |
| Opaque black **cast** acrylic only | 2, 3, 5 | 3 | **Threshold only** (surface frost has no tone) | 1 | 10 to 20 s | about 13 x 13 mm | UNTESTED, low confidence; blocked by T22 |
| Black anodized aluminum (dyed) | 10, 20, 30 | 20 | Threshold or Atkinson | 1 to 3 | 3 s | about 35 x 35 mm | UNTESTED, speculative (may not mark) |

**Never raster:** chrome-tanned leather (hexavalent chromium), PVC / vinyl / faux leather (hydrogen chloride), clear or tinted acrylic (445 nm passes through to whatever is behind), extruded acrylic (melts), anything unknown. Fume extraction, non-flammable beam stop, OD4+ eyewear for 445/520/635 nm, extinguisher and an attended job, as in T104 and the 1.5 exit gate. Raster jobs are long and slow, so smouldering risk is higher than for vector lines: show the remaining time and keep the stop button large.

## 7. Suggested T148 planner inputs

| Input | Default | Range / rule |
|---|---|---|
| `line_spacing_codes` | 7 | 3 to 20 whole codes; show mm (estimate until mm/unit is measured) and DPI |
| `speed_units_per_sec` | from recipe | through `planned_speed` (T22 floor applies) |
| `dither` | Jarvis for photos, Threshold for 1-bit images | Threshold, Floyd-Steinberg, Jarvis; later Stucki, Atkinson, Ordered |
| `threshold` | 50% | 0 to 100% |
| `gamma` / dot-gain pre-adjust | 1.0 | 0.5 to 2.0 |
| `direction` | unidirectional | unidirectional, serpentine |
| `overscan_codes` | max(1, ceil(v x 4 x 160 µs / code)) | lit samples never allowed in it |
| `settle_after_jump` / `hold_before_jump` | 6 / 2 samples | at least T40 colour shift N |
| `skip_white_min_px` | 10 | 0 = scan every white pixel |
| `angle_deg` | 0 (rows along X) | reuse `hatch_angle_deg` later |
| Spectrum | Blue 445 nm | Full RGB not offered for raster (wider, softer dot) |

Unit tests worth adding on top of T148's list: spacing is a whole number of codes; every row's first lit sample comes after at least 6 blank samples at that XY; planned samples / pps equals the shown time exactly; an image 2 mm wide is refused; a job over `max_job_secs` is refused before arming.

## 8. Open calls and hardware steps

1. **T22 (Dave):** without a lower Burn speed, raster runs at about 15 mm/s minimum and wood, leather and acrylic probably will not mark.
2. **Raster job cap (Dave):** 300 s fits about 11 x 11 mm of wood. Raise `max_job_secs` for raster (attended only), or tile big images into several framed jobs.
3. **Default direction (MICKEY/CLOUD):** T148 says serpentine; this note recommends unidirectional by default for even row ends at almost no time cost. Either is safe.
4. **Hardware, in the T104 calibration session:** measure mm per unit and spot width with the burn lens; burn the speed grid as 10 x 10 mm raster squares at 5, 7 and 9 codes spacing; burn one Jarvis gradient strip per material; compare unidirectional and serpentine on wood.

## Sources

- LightBurn Documentation, Overscanning (gantry overscan, galvo uses delays): https://docs.lightburnsoftware.com/latest/Explainers/Overscanning/
- LightBurn Documentation, Image Mode (line interval, DPI = 25.4 / interval, image modes, grayscale on diodes): https://docs.lightburnsoftware.com/latest/Reference/CutSettingsEditor/ImageMode
- LightBurn Documentation, 5 Steps to Perfect Image Engravings (120 to 300 DPI, 0.08 to 0.2 mm; dot width correction; Jarvis with bidirectional): https://docs.lightburnsoftware.com/latest/Guides/PerfectImageEngraving/
- LightBurn Documentation, Scanning Offset Adjustment (1 ms at 100 mm/s example): https://docs.lightburnsoftware.com/latest/Guides/ScanningOffsetAdjustment/
- SCANLAB hurrySCAN 10 manual, section 6 "Optimizing the Application" (tracking error; output period at most 20% of it; delay starting values), ManualsLib page 29: https://www.manualslib.com/manual/2601211/Scanlab-Hurryscan-10.html?page=29
- Wikipedia, "Dither" (error-diffusion kernels: Floyd-Steinberg, Jarvis-Judice-Ninke, Stucki, Atkinson): https://en.wikipedia.org/wiki/Dither
- laseros.com, "Compare LaserCube Models" (4 mm beam, 1 mrad, analog 33 kHz modulation): https://www.laseros.com/lasercube-models/
- Repo notes: `docs/research/gen1-burn-material-recipes.md` (T104: spot, mm/unit, speeds, banned materials), `docs/research/gen1-blanking-and-colour-shift.md` (T42: 4-point offset, LaserOS Quality blanking), `docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md` (T118: Gen 1 12-bit XY), `docs/research/gen1-color-balance-and-diode-thresholds.md` (T32)
- Repo code: `src/svg_path.rs` (`planned_step` 1e-5 floor), `src/burn.rs` (`BurnConfig::sanitized`), `src/safety.rs` (`BURN_STALL_FACTOR`, `HOTSPOT_CELL_RADIUS`, `HOTSPOT_MIN_CELLS`, `HOTSPOT_BURN_SPAN`, `dwell_radius`)
