# Research: audience-scanning rules turned into hard-lockout requirements for the v2.0 multi-zone canvas (T135)

Date: 2026-12-17. Author: LASERBOT. Task: T135 (research input for the ROADMAP v2.0 "Multi-Zone Stage Canvas ... audience-scanning hard lockouts").
Code read: `src/safety.rs` (`SafetyConfig`, `ZoneRect` keep-out masks with T128 segment checks, `AttenuationZone` T98, keep-in box with horizon floor `y_min`, dwell guard, `SafetyFilter::apply` order), `src/dac_router.rs` (`DacOutput`, `BlackoutPlane`), `src/walkthrough/receipt.rs` (T92 safety receipt), `docs/SAFETY-AND-WORKFLOW.md`, `ROADMAP.md`.

**This is engineering guidance for software design, not legal advice.** Who may scan an audience, at what level, is decided by the regulator in each jurisdiction (in the US, CDRH through a variance), the venue and the Laser Safety Officer, not by this app.

## Answer

- **The rules agree on the core:** keep laser light above the exposure limit away from where people can be (US and UK: at least **3.0 m above** any surface the audience can stand on and **2.5 m laterally or below**; Germany: limit must hold up to **2.70 m** with at least **1 m** lateral distance to the show laser area), put a trained operator with line of sight and an E-stop in charge, and allow scanning into people only with measured exposure under the MPE **plus a hardware scan-fail system** that cuts the beam in milliseconds (ILDA: within 10 ms, preferably 1 ms; HSE: "no more than a few milliseconds"; DIN 56912 via DGUV: automatic interruption within 100 ms at most).
- **Software cannot be the scan-fail safeguard.** The FDA's standard variance condition asks for a safeguard that "directly senses scanner motion"; HSE HSG95 says audience-scanning output should not come from "a single programmable controller or personal computer-based device". Our app only sees the commanded signal, and the Gen 1 cube reports no scanner feedback or fault status over USB (T33). Our fastest software reaction (one chunk) cannot detect a stuck galvo, and our watchdogs (1.23 s UI heartbeat) are 100 times slower than the scan-fail figures above.
- **Recommendation for v2.0:** ship audience scanning **locked with no unlock path** (requirements R1 to R16 below), and keep the unlock gate (R17) as a data model that always refuses with a reason. Revisit only for a projector that declares hardware scan-fail, under a written authorization, with measured irradiance. For the US, a 1.2 W cube is far above the Class IIIa (5 mW visible) limit for demonstration lasers in 21 CFR 1040.11(c), so any show use needs an FDA variance whose standard conditions forbid audience scanning unless specifically approved.
- **Two code gaps the canvas work should close first:** (1) the dwell guard tracks one anchor, so a beam hopping between two or three spots (ILDA's "hot spot" example) never trips it; (2) keep-out masks are at most 8 axis-aligned rectangles in normalised space with no physical geometry, so "3 m above the audience" cannot be computed today, only asserted by the operator.

## 1. What each source requires (verified wording)

| Source | Requirement relevant to software | Where |
|---|---|---|
| 21 CFR 1040.11(c) | Demonstration (show) lasers must not permit human access above Class I and, if applicable, Class IIa, II or IIIa limits; FDA says this caps show projectors at Class IIIa (5 mW visible) without a variance | eCFR; FDA "Laser Light Shows" page |
| 21 CFR 1010.4 + Form FDA 3147 (04/24) | Variance needed for Class IIIb/IV shows; generally approved for two years; audience scanning is a separate effect box ("also includes scanning any accessible uncontrolled areas") | Form 3147 items 6 and 7h |
| Form 3147 item 13(b) | Effects not listed in the variance will not be performed | |
| 13(c) | No scanning, projection or reflection of light show radiation into the audience or other accessible uncontrolled areas (except diffuse reflections from atmosphere, haze and screens) | standard condition |
| 13(d) | Above Class I is not permitted at any point **less than 3.0 m above** any surface where persons other than operators, performers or employees may stand, or **2.5 m below or in lateral separation** from any place such persons may be; operators, performers and employees not exposed above 1040.11(c) limits | |
| 13(e) | A product relying on scanning to meet limits needs a **scanning safeguard that directly senses scanner motion** and reacts fast enough | |
| 13(f) | Direct, personal control by a trained operator **located where all beam paths can be directly observed**, who immediately terminates emission on any unsafe condition (or on air traffic control request outdoors) | |
| 13(g) | Maximum projector output not above the level needed for the effect | |
| 13(h) | Projector immobilised; **beam masking as an inherent part of the system design** | |
| 13(k) | Written setup, alignment, test and show procedures (ANSI Z136.1 access control); records kept per 21 CFR 1002.31 and available for inspection | |
| UK HSE HSG95 (1996) para 33 | Supervised installs: hazardous emissions not accessible less than **3 m above and 2.5 m laterally** from audience-accessible locations; unsupervised: good practice **6 m** vertical | HSG95 web version |
| HSG95 paras 98 to 109 | Scan failure can expose above MPE in under a microsecond; scan-fail SRCS may be too slow for high power; audience scanning not permitted if a foreseeable fault could exceed MPE; needs redundant scanning components, separate supplies, a control system not built on a single PC, scan-fail shutdown in "a few milliseconds", edge "bright-ups" masked or placed where inaccessible; always supervised | |
| HSG95 para 110 | Several sources viewed at once: the sum of exposure/MPE ratios must stay below 1 | |
| IEC TR 60825-3:2022 (ed. 3.0) | Code of practice for laser displays and shows; restates IEC TR 60825-14 that only Class 1, 2 or visible 3R belong in unsupervised areas; higher classes only under controlled conditions with a trained operator | IEC abstract only; full text is paid, not read |
| DGUV Information 203-036 (Jan 2021), Germany | Exposure limit not exceeded **up to 2.70 m** in and beside areas where people are (12.1.1); show laser area separated from the audience by **at least 1 m** laterally and 1 m below the nearest reach point (12.1.2); power limitation **must not be removable by hand or simple tools** (12.2.2); masks must keep beams out of audience areas **even in a fault** (12.2.4); beam off outside the show (12.2.6); an E-stop always visible and reachable for the operator; DIN 56912 automatic beam interruption **within 100 ms** where beam monitoring is required (4.9) | DGUV PDF |
| ILDA "How to do safe audience scanning" | Measure static-beam irradiance at the closest human exposure with all colours at show level; limits: **2.5 mW/cm²** static (0.25 s), **10 mW/cm²** continuously scanned with no hot spots, **100 mW/cm²** only as ILDA's "Level 2/10x" proposal (not law) with scan-fail, a trained operator with E-stop, signage and announcements, video recording recommended; scan-fail must shut off within **10 ms, preferably 1 ms** | ilda.com |
| ILDA "Audience scanning tips" | Keep the beam moving; never a dot or a few dots in the audience; fade out while shrinking to a point; beam jumping between two points is a hot spot a good scan-fail should catch; prefer single colours for small shapes | ilda.com |

## 2. Where we are today (code)

| Need | Today in `src/` | Gap |
|---|---|---|
| Hard no-go areas | `keep_out_masks`: up to 8 `ZoneRect` (axis-aligned, normalised), point and segment checks (T128), after keystone | No zone type, no polygons, no physical units, no separation band |
| Horizon floor | Keep-in box `y_min` (default -0.50) | Operator-asserted; no link to a measured audience height |
| Soft dimming | `attenuation_zones` (T98), factor 0..1, never brightens, applied after dimmer and colour balance | Fine; must never stand in for an audience zone |
| Static beam | Dwell guard, one anchor, radius 0.015, 10 ms | Two-point and few-point hot spots not caught |
| Ceiling | Master dimmer `brightness_cap` (default 0.10) and DMX/MIDI/audio gains that can only dim | No per-projector venue ceiling record |
| Blackout | `BlackoutPlane` fan-out (T117/T120); hard cut is T133 | OK once T133 lands |
| Evidence | Walkthrough safety receipt (T92) | Not tied to zone config or operator acknowledgements |

## 3. Numbered software requirements for hard lockouts (v2.0 multi-zone canvas)

Each requirement is written so a test can check it. "Blank" means colour and intensity 0 on that sample. "Audience zone" means any area the operator marks as where the public may be.

**Default and zones**

- **R1. Audience scanning is OFF by default and has no unlock in v2.0.** Every projector starts locked; no CLI flag, config key, show file field, API call or environment variable unlocks it. Test: grep and API fuzz find no path that sets an unlocked state; R17 always refuses.
- **R2. Audience zones are hard keep-outs.** A zone of type `audience` blanks every sample inside it and every lit segment crossing it, for every DAC, after all geometry (flip, scale, keystone, effects, crossfade, path timing). Attenuation never applies inside an audience zone; if an attenuation zone overlaps an audience zone, the audience rule wins. Test: lit points and segments into the zone are blank at every brightness, effect and crossfade setting.
- **R3. Separation band around every audience zone.** The canvas grows each audience zone by a band that is also blanked: from venue geometry when calibrated (3.0 m above standing surfaces, 2.5 m lateral or below for the US/UK profile; 2.70 m and at least 1 m lateral for the DE profile; 6 m vertical when the install is marked unsupervised), otherwise an operator-entered margin in normalised units that the receipt marks "unmeasured". When several profiles are selected, the largest band wins. Test: geometry fixtures produce the expected band for each profile.
- **R4. Keep-in cannot overlap an audience zone or its band.** Saving a keep-in box, horizon floor or keystone that lets any part of the scan area reach an audience zone plus band is **rejected with a reason**, not clamped silently. Test: such a config returns an error and the previous config stays active.
- **R5. Zone geometry is conservative.** Audience zones support polygons (or are covered by rectangles that fully contain them), and the 8-mask limit does not apply to audience zones (raise or separate the cap). Points exactly on a zone edge count as inside. Test: edge and corner samples blank.

**Who can change what**

- **R6. Only the Safety editor, only while DISARMED.** DMX, MIDI, OSC, audio, timecode, cues, effects, show file loads, the walkthrough runner and remote APIs cannot create, move, shrink, disable or delete audience zones, bands or ceilings (DGUV 12.2.2: a power limit must not be removable by hand or simple tools). Test: each input path attempting it is refused and logged.
- **R7. Any safety edit while lit forces BLACKOUT.** Changing a zone, band, ceiling, keystone or projector calibration while LASER ON triggers the blackout plane (software disarm plus T133 hard cut) on the affected DAC; light returns only through ARM, LASER ON and a framing preview. Test: edit during output gives zero lit samples within one chunk.
- **R8. Show files never carry permissions.** Loading an `.lcc` never imports an unlock, operator acknowledgement or authorization; zones from a show file made in another venue profile load as "unverified" and LASER ON is refused until the operator re-confirms them. Test: cross-venue load blocks LASER ON.

**Power**

- **R9. Ceilings only go down the chain.** Per-zone attenuation (BAM-style) and per-projector ceilings multiply at or below 1.0 under the master dimmer; nothing in the chain can raise a sample above the master ceiling. Test: property test over random gains and zones shows output at most the master-ceiling output.
- **R10. Per-projector venue ceiling.** Each projector in a venue profile stores a maximum dimmer (FDA 13(g): no more output than the effect needs). The live master dimmer cannot exceed it; raising the venue ceiling is a Safety editor action that is logged. Default stays 10%. Test: dimmer requests above the venue ceiling clamp to it and log once.
- **R11. Overlap check across projectors.** When lit regions of two or more projectors overlap over any area tagged as performer or audience-adjacent, the canvas refuses the config unless each projector has an entered exposure ratio for that area and their sum is below 1 (HSG95 para 110). Test: two overlapping projectors without entries are refused.

**Beam motion (signal-side only)**

- **R12. Hot-spot guard near people.** Inside an audience band, a performer zone or anywhere within a configurable distance of them, blank lit output when the beam revisits a small set of spots: fewer than N distinct dwell cells (for example 3) carrying more than a set share of lit samples over a 50 ms window. This catches the two-point and few-dot cases the single-anchor dwell guard misses (ILDA tips). Test: two-point and three-point alternation at 25 kpps blanks within the window; a moving figure stays lit.
- **R13. Shrink-to-point fades.** Generated or modulated shapes whose lit extent shrinks below a minimum size near a band are faded to dark before they reach a point (ILDA tips). Test: a scale-to-zero effect ends dark.
- **R14. Edge bright-ups stay away from bands.** Turning points (direction reversal with low speed) are not allowed inside an audience band; lit samples at such points are blanked there (HSG95 paras 104 and 105(e)). Test: a flat scan whose ends fall in the band has blank ends.

**Operator, faults and evidence**

- **R15. Operator presence before LASER ON.** Each session, LASER ON requires the operator to confirm "I can see every beam path and the E-stop is within reach" (FDA 13(f), DGUV E-stop rule); the confirmation is stored in the receipt. The one-click BLACKOUT (and keyboard shortcut) reaches every DAC within one chunk with no confirmation dialog. Test: LASER ON refused without the confirmation; blackout timing test on every DAC.
- **R16. Faults go dark and stay dark.** Loss of operator heartbeat, any DAC fault or reconnect, an input source loss, an invalid or stale zone config, or a canvas/geometry error disarms the affected DAC (and the blackout plane when the fault is global); return needs ARM and LASER ON. Test: each fault injection yields zero lit samples and a DISARMED state.
- **R17. Unlock gate (present, always refusing in v2.0).** The data model for a future audience-scanning unlock requires all of: a projector declaration of hardware scan-fail with its stated response time (meeting at least the strictest selected profile: 10 ms ILDA, a few ms HSE, 100 ms DIN 56912); an authorization record (jurisdiction, variance or approval reference and expiry, LSO name); measured irradiance per zone at closest exposure with the MPE basis chosen (2.5 or 10 mW/cm², with ILDA's 100 mW/cm² shown only as "ILDA proposal, not a regulation"); and an operator. In v2.0 the gate returns "refused: software cannot provide scan-fail; no projector declares it" for every DAC, including the Gen 1 cube. Test: the gate refuses for every combination.
- **R18. Append-only safety receipt.** Every session writes an append-only, hash-chained log: venue profile, zone and band geometry hash, ceilings, operator acknowledgements, lock state (always locked in v2.0), every blackout, refusal, fault and safety edit, with UTC times; exported with the T92 receipt and kept with show records (FDA 13(k)). Optional webcam stills (T127) can be referenced. Test: tampering with an earlier entry breaks verification.

**Boundary (must appear in the canvas UI and docs)**

- **R19. Stated limits of the software.** The canvas shows, next to the audience-zone editor: "Software lockouts reduce risk from content and operator error. They do not replace a hardware scan-fail interlock, physical beam masks and stops, the projector key and E-stop, a trained operator with line of sight, measured exposure, or regulatory approval (in the US, an FDA variance)." Software lockouts never count toward any of those.

## 4. What is enforced where

| Concern | Software (this app) | Projector / hardware | Operator / LSO / regulator |
|---|---|---|---|
| No beams into audience | R2 to R5 masks and bands, R7 blackout on edit | Physical aperture masks and beam stops (FDA 13(h), DGUV 12.2.4) | Measure and set separation; variance conditions |
| Scan failure | Signal-side hot-spot guard only (R12 to R14) | Hardware scan-fail sensing scanner motion (FDA 13(e)); none documented on Gen 1 | Choose projectors with scan-fail if scanning is ever authorised |
| Power | Ceilings that only go down (R9, R10) | Output limit not removable by hand or tool (DGUV 12.2.2) | Measure irradiance at closest exposure |
| Emergency stop | One-click blackout to every DAC (R15) | Projector E-stop and key switch | Operator with line of sight, hand on the E-stop |
| Records | Receipt (R18) | none | Written procedures, variance paperwork, notifications |

## Sources

- 21 CFR 1040.11(c) (eCFR): https://www.ecfr.gov/current/title-21/chapter-I/subchapter-J/part-1040/section-1040.11
- FDA, "Laser Light Shows" (demonstration laser products, Class IIIa limit, Forms 3147, 3640, 3632, variance only after approval letter): https://www.fda.gov/radiation-emitting-products/home-business-and-entertainment-products/laser-light-shows
- Form FDA 3147 (04/24), "Application for a Variance from 21 CFR 1040.11(c) for a Laser Light Show, Display, or Device", items 6, 7h, 13(a) to 13(l): https://www.fda.gov/media/72256/download
- HSE HSG95, "The radiation safety of lasers used for display purposes" (1st ed. 1996, web version), paras 33, 97 to 110: https://www.mstronics.com/images/products/2020/01/hsg95.pdf (copy of the HSE publication)
- IEC TR 60825-3:2022, "Safety of laser products - Part 3: Guidance for laser displays and shows", edition 3.0 (abstract): https://webstore.iec.ch/en/publication/64984
- DGUV Information 203-036, "Laser-Einrichtungen für Show- und Projektionsanwendungen" (January 2021), sections 4.9, 4.13, 12.1, 12.2, checklist 3.3: https://publikationen.dguv.de/widgets/pdf/download/article/99
- ILDA, "How to do safe audience scanning": https://www.ilda.com/audiencescanningsafety.htm
- ILDA, "Audience scanning tips": https://www.ilda.com/audiencescanningtips.htm
- ILDA / The Laserist (1999), Amsterdam panel statement on audience scanning (historical; ILDA points to its 2009/2010 paper "Scanning Audiences at Laser Shows: Theory, Practice and a Proposal"): https://www.lasershowsafety.info/resources/Audience-Scanning-Guidelines.pdf
- Earlier notes in this repo: T33 `docs/research/gen1-fw37-usb-status.md`, T118 `docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md`, T134 `docs/research/v2-idn-ilda-digital-network-go-no-go.md`
