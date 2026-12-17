# Research: Gen 1 1.2 W RGB LaserCube venue-planning numbers (NOHD, MPE, venue profile schema) (T190)

Date: 2026-12-17. Author: LASERBOT. Task: T190 (research input for v1.0 venue profiles).
Local docs checked: `/workspace/lasercube-tasks/us-manual.pdf` (pp. 6-11), `/workspace/lasercube-import-research/lc2019.pdf` (pp. 3-7), `docs/research/v2-audience-scanning-hard-lockout-requirements.md` (T135), `docs/research/operator-safety-receipt-us-uk-eu.md` (T167), `src/safety.rs`, `src/showfile.rs`.

> **PLANNING GUIDANCE ONLY, NOT SAFETY CERTIFICATION.** The calculations in this note are pre-show planning estimates based on published dealer specifications and public IEC 60825-1 / ANSI Z136 summaries. They do **not** certify any venue, show, or audience-scanning setup, and they do **not** replace a calibrated laser power/irradiance meter, measured beam divergence on the actual unit, a trained Laser Safety Officer (LSO), or an approved FDA variance / local regulatory sign-off.
>
> **Standards scope note:** Paywalled full texts of IEC 60825-1, ANSI Z136.1, and ANSI Z136.6 were not read directly. All MPE and NOHD formulas below are taken from public regulatory and industry summaries (ICAO/SKYbrary Doc 3849 Table 2, ANSI Z136.1 public sample excerpts, FDA Form 3147 / 21 CFR 1040, and ILDA safety guidance).

## Answer

1. **Every indoor venue is completely inside the Gen 1 1.2 W stationary NOHD.** Using the published 1.2 W dealer specification (1,200 mW total RGB, 4.0 mm aperture diameter, 1.0 mrad full-angle divergence), the worst-case **0.25 s** (aversion-response) direct-beam NOHD is **241.0 m** (245.0 m conservative `d0 = 0`). At **10 s** (brief intentional viewing) it is **386.9 m**, and at **100 s** (prolonged viewing) the 445 nm Blue photochemical hazard (`C_B = 1.0`, `MPE = 0.10 mW/cm^2`) pushes the NOHD to **940.1 m**. If the dealer's `1.0 mrad` figure is `1/e^2` rather than `1/e` (ANSI/IEC convention), the 0.25 s NOHD rises by `sqrt(2)` to **340.9 m**.
2. **Planning defaults to stationary NOHD + physical separation, not scanned MPE.** At 5 m throw, a stationary 1.2 W beam is **~741x** the 0.25 s MPE; even a fast 50 Hz full-32-degree circle at 10 m still exceeds the repetitive-pulse MPE by **~46x** (even though its 0.25 s average irradiance looks low). More importantly, without a certified hardware scan-fail system (such as Pangolin PASS cutting emission in <= 1 to 10 ms), a galvo stall or USB freeze reverts any scanned graphic to a stationary beam. For v1.0, venue planning must enforce **3.0 m vertical / 2.5 m lateral** separation (US/UK; 2.70 m / 1.0 m in Germany), physical beam-block adjustment, matte opaque beam termination, and T135 software keep-out lockouts.
3. **Store venue planning as a separate, auditable `VenueProfile` (referenced by `.lcc` show files and T167/T168 receipts).** Record physical room geometry (mount height, audience standing height, min/max throw, beam-stop surface and distance), optical inputs used for the planning NOHD, the resulting NOHD/separation check, keep-in/keep-out polygon hashes, max operator dimmer cap, and LSO / variance metadata with operator sign-off.
4. **How Pangolin and X-Laser present this:** Pangolin splits setup into software **Projection Zones + 64x64 Beam Attenuation Map (BAM)** (visual zone dimming/blanking) and optional hardware **PASS** (scan-fail cutoff for audience scanning), while leaving MPE/NOHD measurement to external radiometers and LSO worksheets. X-Laser packages regulatory compliance through its **EZ Variance Kit** and emphasizes physical rules in LaserCube manuals (3.0 m / 10 ft above audience floor, 2.5 m lateral buffer, hardware beam block, matte beam termination, and FDA variance before operation).

---

## 1. Verified vs Inferred Optical Inputs (Gen 1 1.2 W RGB LaserCube)

A key finding from checking our local manuals against Wicked Lasers / X-Laser dealer sheets is that **the local Gen 1 manuals do not publish beam diameter or divergence**, and the Gen 1 line shipped in multiple wattage revisions (1.0 W, 1.2 W, and 2.0 W):

| Parameter | Status | Value | Source / Notes |
| --- | --- | --- | --- |
| Total rated power (1.2 W model) | Verified (dealer spec) | **1,200 mW** (1.2 W) | Authorized Wicked Lasers dealer spec sheet (DJDeals, LaserCube 1.2 W table) |
| Red diode (1.2 W model) | Verified (dealer spec) | **635 nm, 200 mW** | Same dealer table (note: `lc2019.pdf` 1 W lists 637 nm / 150 mW; `us-manual.pdf` 2 W lists 638 nm / 400 mW) |
| Green diode (1.2 W model) | Verified (dealer spec) | **520 nm, 300 mW** | Same dealer table (`lc2019.pdf` 1 W: 520 nm / 100 mW; `us-manual.pdf` 2 W: 520 nm / 400 mW) |
| Blue diode (1.2 W model) | Verified (dealer spec) | **445 nm, 700 mW** | Same dealer table (`lc2019.pdf` 1 W: 445 nm / 700 mW; `us-manual.pdf` 2 W: 450 nm / 1,200 mW) |
| Beam diameter at aperture (`d0`) | Verified (dealer spec; convention unstated) | **4.0 mm** | DJDeals 1.2 W spec table; absent from `us-manual.pdf` and `lc2019.pdf` |
| Beam divergence (`phi`) | Verified (dealer spec; `1/e` vs `1/e^2` unstated) | **1.0 mrad** | DJDeals 1.2 W spec table; absent from `us-manual.pdf` and `lc2019.pdf`. Real multi-mode blue diodes often diverge asymmetrically (fast vs slow axis) |
| Max scan angle | Verified (local manuals) | **> 32 deg** optical | `us-manual.pdf` p. 7, `lc2019.pdf` p. 3-4 |
| Scan speed | Verified (local manuals) | **> 30,000 pps @ 8 deg** (manuals) / **25,000 pps @ 8 deg** (AT-25K dealer spec) | `us-manual.pdf` p. 7; DJDeals table; `src/safety.rs` caps default at 25,000 pps |
| Laser class | Verified (local manuals) | **Class 4** | `us-manual.pdf` p. 7, `lc2019.pdf` p. 3 |
| Measured power / divergence on Nick's specific Gen 1 unit | **Unknown** | Not measured | Requires calibrated thermal/silicon power meter and far-field beam-profile check |

**Why this matters for planning:** Because `1.0 mrad` is quoted without specifying `1/e` (63.2% power, ANSI/IEC NOHD definition) vs `1/e^2` (86.5% power, common diode-laser marketing spec), and because actual diode output can exceed nominal ratings by 10-20%, planning tables below include a divergence sensitivity range from `0.707 mrad` (`1.0 / sqrt(2)`) to `2.0 mrad`.

---

## 2. Visible CW MPE Formulas (400-700 nm, Point Source, `C_6 = 1`)

From public IEC 60825-1 / ANSI Z136.1 summaries (ICAO/SKYbrary Doc 3849 Appendix A Table 2; ANSI Z136.1 public sample excerpts):

| Exposure duration `t` | Governing mechanism | Formula (point source, `C_6 = 1`) | MPE (`W/m^2`) | MPE (`mW/cm^2`) | Applies to |
| --- | --- | --- | --- | --- | --- |
| **0.25 s** (aversion / blink reflex) | Retinal thermal | `18 * t^(-0.25)` | **25.46** (often quoted 25.4) | **2.55** (2.54) | R (635 nm), G (520 nm), B (445 nm), White |
| **10 s** (unintentional / brief viewing) | Retinal thermal | `10` (formula `18 * 10^(-0.25) = 10.12`; standard table rounds to 10) | **10.00** | **1.00** | R, G, B, White |
| **100 s** (prolonged viewing, R & G) | Retinal thermal | `10` (at 520 nm, `C_B = 10^(0.02*(520-450)) = 25.12`, so photo = 25.12 W/m^2 > 10; thermal governs) | **10.00** | **1.00** | R (635 nm), G (520 nm) |
| **100 s** (prolonged viewing, Blue 445-450 nm) | **Retinal photochemical** | `(100 * C_B) / t`, with `C_B = 1.0` for 400-450 nm | **1.00** | **0.10** | **Blue (445 nm)** and **White** (Blue governs) |

Note: For **100 s** combined White, additive thermal power (1.2 W against `10 W/m^2`) gives 386.9 m, whereas the Blue photochemical limit alone (0.7 W against `1.0 W/m^2`) gives **940.1 m** and therefore governs.

---

## 3. Direct Stationary Beam NOHD Tables (Planning Guidance)

Formula (circular far-field intrabeam viewing, unaided 7 mm eye pupil):

```text
NOHD = (sqrt(4 * P / (pi * MPE)) - d0) / phi
Conservative (d0 = 0): NOHD_cons = sqrt(4 * P / (pi * MPE)) / phi
```

### 3.1 Per-Colour and Combined White NOHD (1.2 W Spec: `d0 = 4.0 mm`, `phi = 1.0 mrad`)

| Channel | Wavelength | Power `P` | 0.25 s NOHD (cons. `d0=0`) | 10 s NOHD (cons. `d0=0`) | 100 s NOHD (cons. `d0=0`) |
| --- | --- | --- | --- | --- | --- |
| Red | 635 nm | 200 mW | **96.0 m** (100.0 m) | **155.6 m** (159.6 m) | **155.6 m** (159.6 m) |
| Green | 520 nm | 300 mW | **118.5 m** (122.5 m) | **191.4 m** (195.4 m) | **191.4 m** (195.4 m) |
| Blue | 445 nm | 700 mW | **183.1 m** (187.1 m) | **294.5 m** (298.5 m) | **940.1 m** (944.1 m) [photo] |
| **White (RGB)** | 445/520/635 nm | **1,200 mW** | **241.0 m** (245.0 m) | **386.9 m** (390.9 m) | **940.1 m** (944.1 m) [Blue photo governs; thermal 386.9 m] |

### 3.2 Divergence Sensitivity (1.2 W White, `d0 = 4.0 mm`)

| Assumed full-angle divergence `phi` | Interpretation | 0.25 s NOHD (cons. `d0=0`) | 10 s NOHD |
| --- | --- | --- | --- |
| **0.707 mrad** | If dealer `1.0 mrad` is `1/e^2` (`1/e = 1.0 / sqrt(2)`) | **340.9 m** (346.5 m) | **547.2 m** |
| **1.000 mrad** | Published dealer value taken as `1/e` | **241.0 m** (245.0 m) | **386.9 m** |
| **1.500 mrad** | Typical real-world multi-mode blue fast/average | **160.7 m** (163.3 m) | **257.9 m** |
| **2.000 mrad** | Wide / degraded optics or beam-expander lens | **120.5 m** (122.5 m) | **193.4 m** |

### 3.3 Reference Comparison for Other Gen 1 Manual Wattages (`phi = 1.0 mrad`, `d0 = 4.0 mm`)

- `lc2019.pdf` 1 W diode sum (950 mW): **214.0 m** (0.25 s) / 218.0 m conservative.
- `lc2019.pdf` 1 W rated (1,000 mW): **219.6 m** (0.25 s) / 223.6 m conservative.
- `us-manual.pdf` 2 W model (2,000 mW): **312.3 m** (0.25 s) / 316.3 m conservative.

**Planning conclusion:** Even with a 2x dimmer cap (50% power), NOHD only drops by `sqrt(0.5) = 0.707x` (241 m -> 170 m). Even at our default **10% master dimmer** (120 mW), the 0.25 s NOHD at 1.0 mrad is still **73.5 m**. No realistic software dimmer setting makes a direct stationary Gen 1 beam eye-safe inside a normal room.

---

## 4. Scanned Graphics & Beam-Show Planning Guidance (25 kpps, 7 mm Pupil)

### 4.1 Why Scanned MPE Cannot Replace Stationary NOHD Without Hardware Scan-Fail

Under IEC 60825-1 / ANSI Z136.6 / ILDA audience-scanning practice, a scanned beam creates a train of short pulses as it sweeps past a 7 mm eye pupil. Three rules must **all** be satisfied simultaneously:
1. **Single-pulse limit (Rule 1):** Energy per pass `H_pass <= H_MPE(t_cross)` (for `t_cross < 18 us`, `5e-3 J/m^2`; for `18 us <= t_cross <= 10 s`, `18 * t_cross^0.75 J/m^2`).
2. **Average-power limit (Rule 2):** Time-averaged irradiance over the exposure duration `E_avg <= E_MPE_CW(T)`.
3. **Repetitive-pulse limit (Rule 3):** Single-pulse MPE reduced by `C_5 = N^(-0.25)` where `N` is the number of pulses entering the eye during `T`.

**Illustrative planning check** (1.2 W White at 100%, `d0 = 4 mm`, `phi = 1.0 mrad`, full-width 32 deg circle drawn with 500 pts @ 25 kpps = 50 Hz, 7 mm pupil, 0.25 s exposure = 13 pulses):

| Throw `r` | Beam dia `d_beam` | Stationary `E_stat` (vs 0.25 s MPE) | Scan speed `v_scan` | Crossing time `t_cross` | Per-pass `H_pass` vs `MPE_train` (0.25 s) | 50 Hz `E_avg` (vs 2.55 mW/cm^2) |
| --- | --- | --- | --- | --- | --- | --- |
| **3 m** | 7.0 mm | 3,118 mW/cm^2 (**1,225x**) | 270 m/s | 25.9 us | 0.808 vs 0.0034 J/m^2 (**238x over**) | 4.04 mW/cm^2 (1.6x over) |
| **5 m** | 9.0 mm | 1,886 mW/cm^2 (**741x**) | 450 m/s | 20.0 us | 0.377 vs 0.0028 J/m^2 (**135x over**) | 1.88 mW/cm^2 (under avg!) |
| **10 m** | 14.0 mm | 779.5 mW/cm^2 (**306x**) | 901 m/s | 15.5 us | 0.121 vs 0.0026 J/m^2 (**46x over**) | 0.61 mW/cm^2 (under avg!) |
| **20 m** | 24.0 mm | 265.3 mW/cm^2 (**104x**) | 1,802 m/s | 13.3 us | 0.035 vs 0.0026 J/m^2 (**13.6x over**) | 0.18 mW/cm^2 (under avg!) |
| **30 m** | 34.0 mm | 132.2 mW/cm^2 (**52x**) | 2,703 m/s | 12.6 us | 0.017 vs 0.0026 J/m^2 (**6.4x over**) | 0.08 mW/cm^2 (under avg!) |

**Two critical planning lessons from this table:**
1. **The average-power trap:** At 5 m, 10 m, 20 m, and 30 m, the 50 Hz *average* irradiance looks below 2.55 mW/cm^2, yet the **single-pulse / repetitive-pulse MPE is exceeded by 6x to 135x**. Checking average power alone is unsafe.
2. **Single-fault reality:** Even if a very wide, dim, fast graphic were engineered under MPE, Gen 1 LaserCube has **no certified hardware scan-fail interlock** (PASS-equivalent cutting output in <= 1 to 10 ms). If a galvo stalls, a graphic has corner dwell, or USB freezes, exposure snaps back to the **stationary column** (52x to 1,225x MPE). Therefore, v1.0 and v2.0 planning treats **no audience scanning** as the hard rule (matching T135) and enforces separation distances:
   - **US (FDA Form 3147 / ANSI Z136.6) & UK (PLASA):** >= **3.0 m (10 ft)** vertical above any surface the audience can stand on (6.0 m if unsupervised / without continuous operator control), and >= **2.5 m** lateral separation.
   - **Germany (DIN 56912 / DGUV 203-036, per T135):** >= **2.70 m** vertical and >= **1.0 m** lateral.
   - **Beam termination:** All beams inside the NOHD must terminate on opaque, matte, fire-safe surfaces with no specular reflectors (mirrors, glass, chrome truss, disco balls without LSO approval) and no exit through windows/open doors into public airspace or streets.

---

## 5. What a `VenueProfile` Should Store in `lasercube-control`

Keep venue geometry and safety planning **separate from cues** (a reusable JSON file or embedded block referenced by `.lcc` show files and hashed into T167/T168 live-session receipts) so the same show can be loaded safely in a different room without inheriting stale keep-out zones:

| Field group | Proposed fields | Purpose / Validation |
| --- | --- | --- |
| **Identity** | `schema_version`, `venue_id`, `venue_name`, `room_or_stage`, `created_utc`, `updated_utc` | Audit trail for receipts (T167 P2) |
| **Physical geometry (m)** | `mount_height_m`, `ceiling_height_m`, `audience_floor_height_m` (default 0.0), `audience_max_reach_height_m` (default 2.0), `min_throw_m`, `max_throw_m`, `closest_audience_distance_m`, `horizontal_clearance_m` | Computes geometric separation check against 3.0 m vertical / 2.5 m lateral (or jurisdiction rule) |
| **Beam termination** | `backstop_distance_m`, `backstop_surface` (enum: `matte_wall`, `drape_fire_rated`, `screen`, `other`), `reflective_hazards_cleared` (bool), `windows_or_open_doors_blocked` (bool) | Ensures every beam terminates safely inside the NOHD |
| **Projector optical inputs** | `projector_model` (e.g. `gen1-1.2w`), `rated_power_mw` (R/G/B/total), `aperture_diameter_mm`, `divergence_mrad`, `divergence_basis` (`1/e`, `1/e2_converted`, `measured`), `measured_with_meter` (bool) | Drives transparent, reproducible planning NOHD calculation |
| **Computed planning figures (read-only)** | `nohd_025s_m`, `nohd_10s_m`, `nohd_100s_blue_photo_m`, `venue_inside_nohd` (bool, always true indoors), `jurisdiction` (`US_FDA`, `UK_PLASA`, `DE_DGUV`, `OTHER`), `min_vertical_sep_m`, `min_lateral_sep_m`, `disclaimer` | Displayed as "Planning guidance only, not certification"; warns if `mount_height_m` or scan horizon violates separation |
| **Safety-filter binding** | `safety_config_hash` (SHA-256 of `SafetyConfig` keep-in, keep-out, attenuation zones, keystone), `horizon_y_min`, `max_operator_dimmer_pct`, `physical_beam_block_verified` (bool) | Links physical venue measurements to `src/safety.rs` masks; alerts if zones change after sign-off |
| **Compliance & sign-off** | `operator_name`, `lso_name`, `variance_or_permit_ref`, `audience_scanning_allowed` (hard-locked `false` in v1.0), `signed_off_utc` | Flows into T167/T168 session receipts |

---

## 6. How Pangolin and X-Laser Present This to Operators

- **Pangolin (BEYOND / QuickShow / PASS):**
  - Separates **spatial safety** from **optical MPE certification**. Operators map physical venue areas into **Projection Zones** with per-zone geometric correction, **Mute/Safety Zones**, and a **64x64 Beam Attenuation Map (BAM)** that visually attenuates or blanks specific regions (e.g., audience horizon, cameras, truss).
  - For any audience scanning, Pangolin explicitly requires external radiometer measurement (per ILDA / Greg Makhov method) plus its hardware **PASS (Professional Audience Safety System)** board, which monitors scanner velocity and cuts laser emission in milliseconds on scan failure. BEYOND/QuickShow do **not** claim software-only MPE certification.
- **X-Laser (EZ Variance Kit & LaserCube US Manuals):**
  - Presents compliance around **regulatory paperwork + simple physical separation rules** rather than asking DJs/operators to compute MPE integrals at load-in.
  - The US LaserCube manual (pp. 8-11) states: Class 4 product, FDA variance required in the US, LSO supervision required, **3 m (10 ft) minimum height above audience floor**, **2.5 m lateral buffer**, matte beam termination, and mandatory **physical beam-block adjustment** (with key removed / low-power verification) so no beam can scan into the audience even if software fails.
  - X-Laser's **EZ Variance Kit** streamlines FDA Form 3147 filing (including separate Audience Scanning variance tiers) for serialized X-Laser units.

---

## Open Calls for Dave

1. **VenueProfile scope for v1.0:** Keep `VenueProfile` as a lightweight JSON sidecar / optional `.lcc` section that computes and displays the planning NOHD warning + 3.0 m / 2.5 m checklist and hashes into T168 live-session receipts (recommended, ~1 agent-day), rather than blocking v1.0 on a 3D room visualizer.
2. **Measured specs on Nick's cube:** Decide whether to measure Nick's Gen 1 unit's actual power and far-field beam diameter at 10 m on a wall during a future bench session so the venue profile can switch `divergence_basis` from dealer spec to `measured`.

## Sources

- Local manual: `/workspace/lasercube-tasks/us-manual.pdf` (pp. 6-11: LC-1000 2W specs, Class 4, 3 m vertical / 2.5 m buffer, physical beam block, FDA variance).
- Local manual: `/workspace/lasercube-import-research/lc2019.pdf` (pp. 3-7: LaserCube 1W and 2W specs, Class 4, safety guidelines).
- Authorized Wicked Lasers dealer 1.2 W spec table (1,200 mW; 445/520/635 nm = 700/300/200 mW; 4.0 mm / 1.0 mrad): https://djdeals.com/wicked-lasers-lasercube-1-2w-wifi-laser/
- Public visible CW MPE table (0.25 s = 2.54 mW/cm^2, `1.8 * t^0.75 * 10^-3`, ANSI Z136 reference): https://skybrary.aero/bookshelf/books/3849.pdf (Appendix A, Table 2)
- ANSI Z136.1 public sample / photochemical vs thermal note (400-550 nm lower of thermal and photochemical governs): https://lia.org/sites/default/files/pdf/ansi-standards/samples/Sample%20-%20Z136.1%20-2022-Print.pdf
- ILDA, "How to do safe audience scanning" (MPE validity, static measurement with 1 cm^2 radiometer, irradiance rules): https://www.ilda.com/audiencescanningsafety.htm
- Pangolin, "Projection Zones" & Beam Attenuation Map (BAM): https://wiki.pangolin.com/doku.php?id=beyond:projection_zones-new
- Pangolin, "PASS (Professional Audience Safety System)": https://wiki.pangolin.com/doku.php?id=safety:pass
- Pangolin, "Audience Scanning safety" (William R. Benner, Jr.): https://pangolin.com/blogs/news/audience-scanning-safety-2
- X-Laser, "Variances / EZ Variance Kit": https://www.xlaser.com/pages/variances
- X-Laser, "Laser Safety Basics": https://www.xlaser.com/blogs/news/laser-safety-basics
- Repo prior notes: `docs/research/v2-audience-scanning-hard-lockout-requirements.md` (T135), `docs/research/operator-safety-receipt-us-uk-eu.md` (T167).
