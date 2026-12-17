# Research: Calibrating blanking shift and colour-shift timing with the webcam at 25 kpps (T173)

Date: 2026-12-17. Author: LASERBOT. Task: T173 (feeds the v1.0 path optimizer, T40).
Hardware in scope: LaserCube 1.2W Gen 1 USB at 25 kpps (40.0 us/point) observed by a 720p (1280x720) 15 fps MJPEG webcam.
Code read: `src/cam.rs` (`CAM_W = 320`, `CAM_H = 180`, `MIN_DECODE_INTERVAL = 2 s`, `jpeg-decoder`), `docs/research/gen1-blanking-and-colour-shift.md` (T42: `LD_DEFAULT_OFFSET = 4`, `-9..+9` range). External docs checked on 2026-12-17: Pangolin BEYOND and QuickShow Projector Settings wikis, ILDA Test Pattern standard. Nothing was run on hardware for this note.

## Answer

A **720p 15 fps webcam can calibrate blanking/colour shift to +/- 0.5 to 1 sample (20 to 40 us) at 25 kpps** without needing high frame rate, provided you convert time error into spatial displacement using a **fast, constant-velocity bidirectional comb/vernier pattern** and decode the **native 1280x720** MJPEG frames (not `src/cam.rs`'s downscaled 320x180 telemetry buffer).

- **Why 15 fps works:** a static timing offset puts every laser pass in the exact same wrong wall position. A 500-point laser frame at 25 kpps runs at 50 Hz (20 ms/frame), completing **3.33 full passes per 66.7 ms webcam frame**. Averaging 8 to 15 frames (0.5 to 1.0 s) removes rolling-shutter banding and leaves a sharp stationary spatial measurement.
- **Best calibration pattern:** a **bidirectional dashed comb (zipper) pattern** (alternating left-to-right and right-to-left constant-speed horizontal bars with central lit dashes) at **64 to 100 points per sweep** across ~50% of the camera width (640 px). At 100 pts/sweep (`v = 6.4 px/pt`), a 1-sample offset error produces a **12.8 px bidirectional misalignment** between even and odd rows, well above 720p lens blur (~1 to 2 px). A second **RGB split-bar pass** (separate R, G and B dashes on the same bidirectional rows) checks whether R, G and B share one timing offset or diverge by >= 1 sample.
- **Expected Gen 1 range at 25 kpps:** **+2 to +6 points** (80 to 240 us), centered around **+3 to +4 points** (120 to 160 us), matching both `libLaserdockCore` (`LD_DEFAULT_OFFSET = 4`) and Pangolin's published rule of thumb (3 at 20 kpps, 4 at 30 kpps, 5 at 40 kpps).

## 1. Test patterns that expose a wrong offset

| Pattern | What a wrong offset looks like | Sensitivity | Best for |
|---|---|---|---|
| **Bidirectional dashed comb (zipper) [Recommended primary]** | Even rows (L->R) and odd rows (R->L) shift in opposite directions; a vertical column of dashes splits into a sawtooth/zipper. Zero error = dashes line up in a straight vertical column | **2x** (`2 * v_px` per sample); self-referencing (no wall fiducial or geometric calibration needed) | Automated webcam measurement of global blanking/colour shift |
| **Bidirectional RGB split-comb [Recommended secondary]** | Same alternating L->R and R->L rows, with three vertically stacked dash columns: pure Red, pure Green, pure Blue | **2x** per channel (halved on R/B by MJPEG 4:2:0 chroma subsampling, still >= 6.4 chroma px/pt at 100 pts/sweep) | Detecting per-channel diode/DPSS timing skew (>= 1 sample) |
| **Dashed square / stepped box** | Blanking shift too small -> bright tails overshoot into blank gaps and corners bleed; shift too large -> gaps open before corners and trailing corners clip dark | **1x** (`v_px` per sample); confounded by corner dwell and galvo overshoot | Human visual verification after webcam sweep |
| **Dot grid (blanked jumps between lit dots)** | Dots smear into comets/tails pointing into or out of each jump vector | High for gross error, but jump velocity varies with jump length and galvo settling, making exact integer-sample fitting noisy | Sanity check for blanking-anchor / settle-point tuning, not primary shift fit |
| **ILDA 30kTest (horizontal lines below purple Y)** | Standard human tuning target: horizontal bars shift left or right relative to short vertical reference ticks | **1x** to **2x** depending on scan direction | Industry reference (used by QuickShow/BEYOND); unnecessarily complex for webcam CV |

**Why the bidirectional dashed comb wins for webcam automation:**
1. Every lit dash occurs in the **linear middle 40%** of a constant-speed horizontal ramp (with blanked lead-in/lead-out overscan at both ends), so galvo corner acceleration and overshoot are completely excluded from the measurement.
2. Comparing even-row centroid `x_even` against odd-row centroid `x_odd` cancels camera perspective, wall angle, and projector XY offset; the optimal offset is simply the integer `k` that minimizes `|x_even(k) - x_odd(k)|`.

## 2. What a 720p (1280x720) 15 fps camera can and cannot resolve at 25 kpps

At **25 kpps**, 1 sample = **40.0 us**. If the projected pattern spans **640 px** (50% of a 1280 px wide 720p frame) in `N` points along a constant-velocity horizontal sweep, the spatial shift per sample is `v_px = 640 / N`:

| Points per horizontal sweep (`N`) | Sweep time | Single-sided shift (1 pt) | Bidirectional comb delta (1 pt) | Effective R/B chroma delta (4:2:0 MJPEG) | Verdict |
|---|---|---|---|---|---|
| **64 pts** | 2.56 ms | 10.0 px | **20.0 px** | 10.0 px | Very sharp; check galvo linearity on Gen 1 at wide angle |
| **100 pts [Recommended]** | 4.00 ms | 6.4 px | **12.8 px** | 6.4 px | Sweet spot: gentle on 25 kpps galvos, > 6x above 720p blur |
| **160 pts** | 6.40 ms | 4.0 px | **8.0 px** | 4.0 px | Safe fallback for narrow projection or softer focus |
| **320 pts** | 12.80 ms | 2.0 px | **4.0 px** | 2.0 px | Marginal; bloom or 4:2:0 chroma blur approaches 1-pt error |

### What 720p 15 fps CAN resolve
- **Integer sample offsets (`+/- 1 pt`, 40 us)** with high confidence when `v_px >= 4 px/pt` and frames are decoded at native **1280x720**.
- **Sub-sample interpolation (~0.25 to 0.5 pt, 10 to 20 us)** by fitting the linear zero-crossing of `(x_even - x_odd)` across an offset sweep (e.g., `k = 0..+8`), useful to tell whether the true lag is closer to +3 or +4.
- **Per-channel R/G/B skew >= 1 sample** on the RGB split-comb if peak brightness is kept below sensor saturation.

### What 720p 15 fps CANNOT resolve (and how to avoid false readings)
1. **Sensor bloom / clipping (biggest failure mode):** A 1.2W Class 4 beam saturates a webcam easily, producing a 10 to 30 px white halo that erases dash edges and clips R, G, and B to `255`. **Mitigation:** run calibration at low framing dimmer (5% to 15% under operator cap) and/or fixed low webcam exposure so peak pixel luma stays in **120 to 220** (reject any frame where > 5% of dash pixels clip at 255).
2. **Rolling-shutter partial-frame banding:** If webcam exposure is shorter than one laser frame period, a single 15 fps frame may miss some rows. **Mitigation:** keep the calibration frame compact (**<= 500 pts = 20 ms at 25 kpps**, giving 3.33 laser passes per 66.7 ms camera frame) and **average 8 to 15 frames** (0.5 to 1.0 s) per offset step.
3. **MJPEG 4:2:0 chroma subsampling:** Standard webcam MJPEG halves R and B spatial resolution to 640x360. For global blanking/colour shift, measure on **green or luma (Y)** (full 1280x720); for per-channel R/G/B skew, keep `v_px >= 6 px/pt` so even halved chroma resolution gives >= 6 px per sample.
4. **Downscaled `src/cam.rs` buffer:** `src/cam.rs` currently downscales to `320x180` and decodes at most once every 2 s (`MIN_DECODE_INTERVAL`) for emission watching. Calibration must read the raw 1280x720 JPEG stream directly (as an offline/explicit calibration mode, never touching the safety watcher's mutex or cadence).
5. **Transient jitter / galvo ringing:** Multi-frame averaging measures only mean static lag, not single-frame USB jitter or mechanical overshoot.

## 3. How BEYOND, QuickShow and LaserOS expose these settings and typical ranges

| Software | Exposed timing control | Unit & sign | Typical range / defaults | Per-colour R/G/B timing? | Source |
|---|---|---|---|---|---|
| **Pangolin BEYOND** | Projector Settings -> Scan Rate -> **Color/Blanking shift** (plus separate Blanking/Path Optimization anchors & spacing) | Points (samples), positive values delay colour relative to XY | **3** at 20 kpps, **4** at 30 kpps, **5** at 40 kpps (nearly all published 30k profiles use **4**) | Public Projector Settings docs document one shared Color/Blanking shift; Color Settings tab adjusts per-channel R/G/B amplitude/curves, not timing delay (per-channel timing in specific DACs/builds not verified) | Pangolin Wiki `beyond:projector_settings-new`, `examples:projector_settings` |
| **Pangolin QuickShow** | Projector Settings -> Scan Rate -> **Color Shift** (Color/Blanking shift), tuned via ILDA 30kTest | Points (samples), colour delayed relative to XY | Explicitly documented rule: **20 kpps = 3**, **30 kpps = 4**, **40 kpps = 5** (~125 to 150 us lag) | No (single shared shift; Color Settings tab is min/max voltage and linear/log curve) | Pangolin Wiki `quickshow:projector_settings` |
| **LaserOS / `libLaserdockCore`** | Closed LaserOS UI has **no timing slider** ("Shift Color" is hue rotation). Open `libLaserdockCore` has `m_offset` in `ldHardwareFilter.cpp` | Signed integer points (samples): `+N` delays colour, `-N` delays XY | Clamped to **`-9..+9`**; default **`LD_DEFAULT_OFFSET = 4`** (133 us at 30 kpps, 160 us at 25 kpps); `LD_DEFAULT_PRO_OFFSET = 2` unused | No (one shared `m_offset` moves RGB and blanking together) | T42 (`docs/research/gen1-blanking-and-colour-shift.md`) |

**Expected offset range for Gen 1 class projectors at 25 kpps:** **+2 to +6 points** (80 to 240 us), with **+3 or +4 points** most likely. Direct-diode RGB modules typically have < 10 us inter-channel skew (sub-sample at 40 us/pt), so a single shared shift should be sufficient unless the RGB split-comb reveals a >= 1-sample lag on one diode.

## 4. Recommended webcam calibration workflow (for T40 / path optimizer)

1. **Preconditions (safety unchanged):** Operator manually arms the laser at low framing brightness (5% to 15%, under operator dimmer cap) aimed at a matte flat wall filling ~40% to 60% of the 720p camera frame. Calibration never auto-arms and stops immediately on BLACKOUT or E-stop.
2. **Dark baseline & exposure check:** Capture 5 dark frames (mean dark frame `D`), then project the bidirectional comb at `k = +4` and check peak pixel luma. If peak > 235 (blooming) or < 60 (too dim), prompt operator to lower/raise dimmer before sweeping.
3. **Sweep `k = 0..+8` (or `-2..+8`):** For each integer offset `k`:
   - Stream the 500-point bidirectional comb (4 rows: 2 L->R, 2 R->L; 100 pts/sweep; 20-pt blanked overscan at each end; 12-pt lit dash in the center).
   - Wait 150 ms for USB buffer flush, then capture and average **10 native 1280x720 frames** (~0.67 s at 15 fps) and subtract `D`.
   - For each row band, compute the horizontal intensity centroid `x_i` (using luma pixels above 30% of row peak).
   - Record signed error `e(k) = mean(x_even) - mean(x_odd)`.
4. **Fit & verify:**
   - Check that `e(k)` is monotonic across the sweep with slope near `2 * v_px` (sanity check that the camera actually saw the comb and did not lock onto room reflections).
   - Pick `k_best` minimizing `|e(k)|`, and report the linear zero-crossing `k_exact` (e.g., `+3.7 pts -> recommend +4 pts`).
   - Run one **RGB split-comb** pass at `k_best`: if `|e_R - e_G|` or `|e_B - e_G|` exceeds `0.75 * 2 * v_px`, flag per-channel skew in the report; otherwise confirm a single shared offset is sufficient.
   - Show the operator the averaged before (`k = 0`) and after (`k = k_best`) crops plus a dashed-square visual check before saving `k_best` to the projector profile.
5. **Total wall time:** 9 steps x ~0.85 s + baseline + RGB check = **~10 to 12 seconds**.

## 5. Open calls for Dave

1. **Calibration UI scope:** build this as a manual CLI/walkthrough helper first (e.g., `lasercube-control calibrate-shift --cam-url ...`) or add a "Webcam Shift Check" button inside the v1.0 web UI?
2. **Per-channel R/G/B offset:** keep T40's single shared `-9..+9` offset (matching `libLaserdockCore`, QuickShow and BEYOND) unless the RGB split-comb test on our actual Gen 1 unit shows a >= 1-sample inter-channel skew? (Default recommendation: yes, measure first, do not add per-channel complexity unless the bench data demands it.)

## Sources

- Pangolin Wiki, BEYOND Projector Settings (Color/Blanking shift, Wide Angle Compensation, path optimization): https://wiki.pangolin.com/doku.php?id=beyond:projector_settings-new
- Pangolin Wiki, Projector Settings profiles (Color Shift = 4 at 30 kpps across published profiles): https://wiki.pangolin.com/doku.php?id=examples:projector_settings
- Pangolin Wiki, QuickShow Projector Settings (Color Shift 20k=3 / 30k=4 / 40k=5, ILDA 30kTest tuning below purple Y): https://wiki.pangolin.com/doku.php?id=quickshow:projector_settings
- ILDA Test Pattern 95 Rev 002 specification: https://www.ilda.com/resources/StandardsDocs/ILDA_TestPattern95_rev002.pdf
- Repo: `docs/research/gen1-blanking-and-colour-shift.md` (T42: `libLaserdockCore` `LD_DEFAULT_OFFSET = 4`, `-9..+9` range), `src/cam.rs` (`CAM_W = 320`, `CAM_H = 180`, `jpeg-decoder`)
