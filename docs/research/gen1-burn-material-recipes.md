# Research: Burn studio material recipes for the Gen 1 LaserCube 1.2W (T104)

Date: 2026-12-17. Author: LASERBOT. Task: T104 (v1.5 research, ROADMAP section 4 "Burn / Engraving Studio" material recipe library).
Code read: `src/burn.rs` (`BurnConfig`, `BeamSpectrum`, framing level, passes/cooldown clamps), `src/svg_path.rs` (`planned_step`, `planned_speed`, hatch fill), `docs/decisions/P1-P2-options.md` (P2 speed floor), `docs/SAFETY-AND-WORKFLOW.md` (Burn stall guard, framing gate), ROADMAP section 4 exit gate. Sources checked on 2026-12-17 (list at the end). Nothing was burned, emitted or measured for this note.

**Every number in the recipe table is UNTESTED.** No published per-material settings exist for a LaserCube (Wicked Lasers only says "experiment"), so the values are scaled from published diode-engraver settings by energy per millimetre and spot size. They are starting points for the ROADMAP 1.5 exit-gate burn calibration, not defaults to ship.

## Answer

- **The hardware is a weak, wide-spot burner.** The Gen 1 1.2W is 445 / 520 / 635 nm at 700 / 300 / 200 mW, 4 mm beam, about 1 mrad divergence (laseros.com model table; a CUBE2 manual lists the same 700/300/200 mW). Burning needs Wicked Lasers' **25 cm focal length "burn lens"** (sold alone, later in the Optics Kit as the "25 cm focus lens for etching/burning", also called the blur lens), with the target about **25 cm (9.8 in)** from the cube. Estimated focused spot: about **0.25 mm** (f x divergence = 250 mm x 1 mrad), so about **14 W/mm2 blue-only** versus several hundred W/mm2 for a 5 to 10 W hobby diode engraver. PCMag (2019) found it "works well with soft materials like leather and wood", needs a lot of trial and error, and "won't be engraving glass or metal".
- **Recipes (untested, details in section 2):** blue-only 445 nm at focus; wood about **1 to 3 mm/s**, veg-tan leather about **2 to 6 mm/s**, dark (opaque black cast) acrylic about **1 to 5 mm/s** surface frost only, black anodized aluminum about **5 to 30 mm/s** speculative (may not mark at all). 1 to 3 passes, cooldown 3 to 20 s depending on material, hatch spacing about 0.2 mm.
- **This collides with today's planner floor (P2 / T22).** `planned_step` floors the step at `1e-5` units per point, so at 25 kpps nothing runs slower than **0.25 units/s**. If one field unit is about 60 mm at 25 cm (estimate, see section 3), 0.25 units/s is about **15 mm/s**, which is 3 to 10 times too fast for wood, leather and acrylic at 0.7 W. Options: run Burn at a lower pps (the floor scales with pps: 10 kpps gives 0.10 units/s, 5 kpps gives 0.05 units/s), lower the `1e-5` floor, or add passes. Measure mm per unit (section 3) before Dave decides T22.
- **Full RGB is not 1.7x blue.** 1.2 W total, but the three beams are separate diodes that are not perfectly co-aligned, and 520 / 635 nm are absorbed less than 445 nm by pale wood and leather. Expect roughly 1.2 to 1.4x the blue-only speed with a wider, softer line (estimate). Keep **Blue 445 nm as the default** for lines and fine hatch; offer Full RGB for darker, broader fills only. Full RGB also means eyewear must cover all three wavelengths (it already must, since stray red and green leak).
- **Fumes and fire:** never chrome-tanned leather (hexavalent chromium), never faux leather / PVC / vinyl (hydrogen chloride), acrylic gives off methyl methacrylate (flammable, irritant), wood smoulders at these slow speeds. Fume extraction, a non-flammable beam stop behind the work, OD4+ eyewear for 445/520/635 nm, an extinguisher and never leaving a job unattended are all already in the 1.5 exit gate and should be repeated in the UI.

## 1. What is known about the burn optics

| Item | Value | Source / status |
|---|---|---|
| Diodes (1.2W Gen 1) | 445 nm 700 mW, 520 nm 300 mW, 635 nm 200 mW | laseros.com model table; CUBE2 manual (manuals.plus) |
| Raw beam | 4 mm diameter, about 1 mrad divergence | laseros.com model table (listed for the family, not per model) |
| Modulation | analog, 33 kHz (Gen 1 / WiFi class) | laseros.com model table |
| Burn lens | 25 cm focal length; same part as the "blur lens"; ND8 safety lens sold alongside | Wicked Lasers Optics Kit video (2021); avBYFP Optics Kit listing |
| Working distance | target about 25 cm (9.8 in) from the cube | Wicked Lasers "How to Burn Images with LaserOS" (2020) |
| LaserOS burn controls | hidden until Settings, General, Debug, type "burn"; one "burn speed" slider with no units | same video; PCMag 2019 calls the slider "poorly defined" |
| Focused spot | about 0.25 mm (250 mm x 1 mrad) | **estimate**; multimode diode beams are often worse on one axis |
| Depth of focus | about +/-10 to 15 mm before the spot doubles (2 mm beam radius over 250 mm gives a 0.008 rad cone) | **estimate** |
| Chromatic focus shift | 635 nm focuses about 5 mm further than 445 nm in a simple crown-glass singlet (n changes about 0.01) | **estimate**, inside the depth of focus |
| Usable field | unknown; the lens aperture, not the galvo range, probably sets it | **measure** (section 3) |

Power density comparison (estimate): blue-only 0.7 W over a 0.25 mm spot is about 14 W/mm2; Full RGB, if fully overlapped, about 24 W/mm2. A 5 to 10 W optical hobby diode at about 0.08 mm is several hundred to over 1000 W/mm2. Low intensity loses more heat to conduction, so linear energy scaling is optimistic; the table already halves the scaled speeds for that.

## 2. Recipe table (all UNTESTED)

Method: take a published diode setting, convert to energy per millimetre (W / (mm/s)), keep that energy for 0.7 W, then multiply by the spot ratio (about 0.1 mm reference / 0.25 mm cube, so x0.4; x0.32 for the 0.08 mm anodizing reference) to keep fluence per area, then centre the test grid at about half to two-thirds of that.

| Material | Reference used | Scaled speed at 0.7 W | Grid to burn (blue 445 nm, at focus) | Passes | Cooldown | Hatch spacing | Expected result | Status |
|---|---|---|---|---|---|---|---|---|
| Solid hardwood / plywood (pale, e.g. basswood, birch) | Solid wood engrave 90% at 1000 mm/min on 3 W = 0.16 J/mm (BurnBadger); basswood engrave 0.11 J/mm | 4.4 mm/s energy-equal, 1.8 mm/s after spot ratio | 0.5, 1, 2, 3 mm/s | 1 to 3 (darker with each, smoulder risk rises) | 3 to 5 s (default 3 s is fine) | 0.20 mm | brown line or fill; no cutting | UNTESTED |
| Veg-tan leather (natural, undyed or light) | Real leather engrave 60% at 1500 mm/min on 3 W = 0.072 J/mm (BurnBadger) | 9.7 mm/s energy-equal, 3.9 mm/s after spot ratio | 1.5, 3, 4.5, 6 mm/s | 1 to 2 | 5 to 10 s (scorch and smell build up) | 0.20 mm | dark brown mark; no cutting | UNTESTED |
| Dark acrylic (opaque black **cast** PMMA only) | no numeric diode reference; ZapCraft: opaque black cast frosts best, clear and tinted pass 445 nm through, extruded melts | not scaled | 1, 2, 3, 5 mm/s | 1 (2 only after a long cooldown) | 10 to 20 s (melt and flame risk) | 0.25 mm | light frost or shallow melt line; varies by pigment brand | UNTESTED, low confidence |
| Black anodized aluminum (dyed anodize) | 5 to 10 W diode bleach at 100% and 715 mm/s, 318 LPI (about 0.08 mm) = about 0.01 J/mm (Pass Depth) | 67 mm/s energy-equal, 21 mm/s after spot ratio | 5, 10, 20, 30 mm/s | 1 to 3 | 3 s | 0.20 mm | white/grey dye bleach if the intensity threshold is reached; may not mark at all at 14 W/mm2 | UNTESTED, speculative |

Full RGB rows: start each grid at about 1.2x the blue speed, then compare line width and tone with the blue result. Do not use Full RGB on acrylic or anodized aluminum (red is reflected or transmitted, not absorbed, and only adds stray light).

What to log per grid cell in the calibration run: material and batch, distance, spectrum, pps, requested and planned speed (units/s and measured mm/s), passes, cooldown, hatch, result photo, smoke or flame yes/no. That table becomes the shipped recipe library.

## 3. Mapping recipes onto our API

- **Speed units.** `speed_units_per_sec` is in field units (the field is -1..1, so 2 units wide). Recipes are physical (mm/s), so the library must store mm/s and convert with a measured **mm per unit** for the burn distance and lens: frame a 1.0 x 1.0 unit square at the 12% framing level, burn it once on card, measure. Estimate until then: a LaserCube WiFi draws a picture about half as wide as the throw distance at full size (laseros.com throw-distance guide); if Gen 1 matches, the field is about 125 mm wide at 25 cm, about 60 mm per unit, so 0.25 units/s is about 15 mm/s and 0.05 units/s about 3 mm/s. The burn lens aperture may clip that field; measure it.
- **Speed floor (T22).** Planned speed = max(request, `1e-5` x pps). At 25 kpps the floor is 0.25 units/s, so every wood, leather and acrylic row above is out of reach today. Cleanest fix is a Burn-only pps (for example 5 kpps, giving a 0.05 units/s floor) or a smaller step floor; both keep the stall guard correct because it already uses `planned_speed`. Check that the chosen pps is inside the Gen 1 rate range already allowed by `SafetyConfig`.
- **Job length.** Hatch fills get long at these speeds: a 20 x 20 mm fill at 0.2 mm spacing is about 2000 mm of line, about 1000 s per pass at 2 mm/s. T108 already refuses a job longer than `max_job_secs`; recipe presets should set a matching job limit or warn.
- **On/off timing.** At burn speeds the T42 colour/blanking shift (4 points, 160 us at 25 kpps) moves the line end by well under 0.01 mm, so it does not matter for burning; keep the Show value. What matters is galvo settle after a blanked jump: start each lit polyline with a few ms of **blanked** points on the start coordinate (suggest 2 to 5 ms, untested), blank at the end before jumping, and never add lit dwell at corners (the constant-velocity planner already avoids it; the Burn stall guard catches a parked beam). Diode rise time at 33 kHz analog modulation is tens of microseconds, negligible.
- **Focus procedure.** Distance from the burn lens, not the cube face, should be logged. Find focus with a ladder: short lines at 235, 240 ... 265 mm on card, pick the thinnest. The framing outline is hard to judge through OD4+ eyewear; use a camera, never the naked eye.
- **Spectrum.** `BeamSpectrum::BlueOnly445nm` stays the default (matches every row). Full RGB is an opt-in per recipe.

## 4. Fume, fire and beam risk notes

| Material | Fumes | Fire | Beam |
|---|---|---|---|
| Wood | smoke and fine particulates, resins; extract outdoors | **high at slow speed**: smouldering and flare in hatch fills; resinous softwoods and thin ply worst | matte, low reflection |
| Veg-tan leather | strong smell, particulates; extract | low to medium (scorch) | matte |
| Chrome-tanned leather | **do not burn**: laser cutting leather emits hexavalent chromium (ACS Chem. Health Saf. 2024) | | |
| Faux leather, PVC, vinyl | **never**: hydrogen chloride / chlorine (ScienceDirect study on PVC laser fumes; Pass Depth never-laser list) | | |
| Acrylic (PMMA) | methyl methacrylate monomer and other VOCs (ACS Chem. Health Saf. 2023, CO2 cutting); flammable, irritant; extract | **medium to high**: PMMA burns with an almost invisible flame once it melts | **clear and tinted sheets pass 445 nm through**: put a non-flammable beam stop behind; glossy surfaces reflect |
| Anodized aluminum | small amounts of dye/sealant fumes | low | **specular reflection hazard** if the beam reaches bare metal or a polished edge; keep the plate flat and square to the beam, enclose |

General: the cube is Class 4 at every wavelength. The burn lens makes the beam converge to focus and then diverge strongly (about 16 mrad full angle), so the hazard falls off faster behind the work than an unfocused show beam, but scattered and reflected light near the work is still hazardous. Required kit (same as the ROADMAP 1.5 exit gate): OD4+ eyewear rated for 445, 520 and 635 nm, a controlled enclosure, fume extraction, a non-flammable beam stop (fire brick or matte black steel, not shiny aluminum), an extinguisher in reach, and a person watching the whole job. Wicked Lasers gates burn in LaserOS behind a safety video and a hidden debug command; our framing gate, Burn-only stall guard, pause/re-frame and job watchdog already go further.

## 5. Open items for the calibration session

1. Measure mm per unit and the usable field with the burn lens at 25 cm (blocks T22 and the recipe library).
2. Measure blue-only and Full RGB line width at focus (checks the 0.25 mm estimate).
3. Burn the four grids above on labelled scraps, one material per session, and record the table in section 2.
4. Decide the Burn pps or speed floor (T22) once item 1 is known.

## Sources

- laseros.com, "Compare LaserCube Models" (technical specs: beam 4 mm, 1 mrad; 445/520/635 nm 700/300/200 mW; analog 33 kHz): https://www.laseros.com/lasercube-models/
- laseros.com blog, "Laser Projector Throw Distance" (WiFi picture about half the distance wide): https://www.laseros.com/blog/laser-projector-throw-distance/
- manuals.plus, LaserDock CUBE2 owner's manual specs (1200 mW: blue 700, green 300, red 200 mW): https://manuals.plus/laserdock/cube2ultra-laser-cube-manual
- Wicked Lasers, "How to Burn Images with LaserOS and LaserCube" (2020-01-29; burn lens, 25 cm distance, debug "burn", burn speed slider): https://www.youtube.com/watch?v=MuQhJF0DS0s
- Wicked Lasers, "Lasercube Optics Kit" (2021-09-08; 25 cm focus lens for etching/burning, ND filter lens): https://www.youtube.com/watch?v=PPXrCkUYSDs
- avBYFP, Wicked Lasers LaserCube Optics Kit listing (blur lens 25 cm focal length, ND8 safety lens): https://www.avbyfp.com/products/wicked-lasers-lasercube-optics-kit
- PCMag, "Wicked Lasers LaserCube Review" (2019-07-29; burning works on leather and wood, optional $29 etching lens, no glass or metal): https://www.pcmag.com/reviews/wicked-lasers-lasercube
- BurnBadger, "Diode laser settings by material (3 to 20 W)" (energy-per-mm scaled tables; solid wood, basswood, real leather): https://burnbadger.com/laser-settings
- Pass Depth, "Anodized aluminum on a Diode 5 to 10 W" (bleach settings, never-laser list): https://passdepth.com/tools/settings/diode-10w-anodized-aluminum-engrave
- ZapCraft, "Black Acrylic on Diode Lasers: Cast vs Extruded" (445 nm passes clear acrylic; opaque black cast works best): https://zapcraft.net/black-acrylic-diode-laser
- MakerFacts, "Can a Diode Laser Engrave Metal?" (blue diode marks anodized and coated metal, not bare metal): https://makerfacts.com/laser/materials/diode-laser-capabilities/
- ACS Chemical Health and Safety (2024), "Airborne Hexavalent Chromium and Particulate Matter Emissions during the Laser Cutting of Leathers": https://pubs.acs.org/achsc5/article/31/4/306/883507/Airborne-Hexavalent-Chromium-and-Particulate
- ACS Chemical Health and Safety (2023), "Characterization of Emissions from Carbon Dioxide Laser Cutting Acrylic Plastics": https://pubs.acs.org/doi/10.1021/acs.chas.3c00013
- "Fumes generated during laser processing of polyvinyl chloride (PVC)", Optics and Laser Technology (ScienceDirect): https://www.sciencedirect.com/science/article/abs/pii/003039929593956R
