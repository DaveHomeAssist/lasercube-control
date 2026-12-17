# Research: what an operator safety receipt should record (US, UK, EU practice) and what ours lacks (T167)

Date: 2026-12-17. Author: LASERBOT. Task: T167 (follows T92 run safety receipt and T135 R15 / R18).
Scope: what US (FDA variance holders), UK (HSG95 and the PLASA guidance that replaced it) and EU / German practice expect a laser operator or LSO to record for a show, and how long to keep it; then a gap check against what `lasercube-control` records today.
Method: code read of `src/walkthrough/receipt.rs`, `src/walkthrough/runner.rs`, `src/events.rs`, `src/safety.rs`, `tools/walkthrough/*.json`; primary texts: Form FDA 3147 (04/24), 21 CFR 1002.30 and 1002.31 (eCFR), HSE HSG95, PLASA "Safety of Display Lasers" (1st ed. April 2016), DGUV Information 203-036 (January 2021), OStrV, ArbSchG section 6. Not legal advice. Paywalled standards (ANSI Z136.1, Z136.6, DIN 56912, IEC TR 60825-3) were not read in full; nothing below relies on their wording.
Labels: **Verified** (quoted or paraphrased from a cited source), **Practice** (recommended good practice in guidance, not a legal duty), **Unknown**.

## Answer

1. **What we record today.** Only walkthrough runs write a receipt: `receipt.json` (format `lasercube-safety-receipt`, version 1) and `receipt.md` in the run's evidence folder (`verification/<date>-<name>-<dry|live>-<sim|usb>-<HHMMSS>Z/`), written once at the end of the run by `src/walkthrough/receipt.rs`. It holds: walkthrough name and title, operator (from the walkthrough file), LIVE or DRY RUN, hardware or simulator, result and reason, start and end UTC, every ASK / GATE check with question, answer, stage and answer time, blackout lines, `/api/live` camera and relatch readings, and PAUSED state with who set it and when (never the reason text). Normal `serve` sessions write no receipt. The session event log (`src/events.rs`: arm, LASER ON, blackout with reason, watchdog trips, mode, cue, settings, USB, rejected requests, with source and time) lives in memory only and is lost when the engine stops unless someone clicks Export Log.
2. **What practice asks for.** The common core across US, UK and DE is: written setup, alignment and test procedures; the results of safety tests (especially the E-stop / emergency cut-off test before each performance); daily alignment check logs; who operated and who is accountable; records of each show including incidents or "no incident"; and documents kept available for inspection. Only the US gives a fixed retention period: **5 years from the date of the record** (21 CFR 1002.31(a), via Form 3147 item 13(k)). Germany requires inspection results to be recorded and a current inspection proof carried with the laser, and requires the risk assessment and measurement results to be documented, but sets no fixed period for laser records (the 30-year rule in OStrV section 3(4) is for UV only). UK guidance gives no retention period.
3. **Biggest gaps in our receipt:** it exists only for walkthrough runs, not live shows; it has no record of the safety settings in force (keep-in box, keep-out masks, attenuation zones, dimmer cap); no E-stop / interlock / key test result as a named field; no venue, show or variance / permit reference; no software version; no post-show incident statement; no operator sign-off; no integrity protection (T135 R18 asked for an append-only, hash-chained log, which is not built); and the engine event log is not saved.
4. **Recommendation (prioritised):** (P1) write a session receipt for every `serve` session that reaches ARM, and save the engine event log to disk; (P1) record the safety configuration snapshot and its hash at ARM and on every safety edit; (P1) add named pre-show check results (E-stop test, keys, interlock seated, beam block, glasses, zone clear, spotter); (P2) add show identity (venue, show name, date), software version and commit, operator and LSO / variance holder reference; (P2) add a post-show statement (no incident, or what happened), dated and signed by the operator; (P3) hash-chain the receipt (R18) and keep receipts with show records for at least 5 years. Paperwork that belongs to the LSO, not to software: variance application and approval letter, written procedures, risk assessments, training and instruction records, authority notifications.

## 1. What our receipt records today

| Item | Today | Where |
|---|---|---|
| Trigger | End of every walkthrough run, dry runs too | `src/walkthrough/runner.rs` ("Safety receipt (T92)") |
| Files | `receipt.json` + `receipt.md`, rebuilt from `timeline.txt` and `result.json` | `src/walkthrough/receipt.rs` |
| Format | `lasercube-safety-receipt`, version 1 | same |
| Identity | `walkthrough`, `title`, `operator` (operator comes from the walkthrough JSON, e.g. "Nick") | same; `tools/walkthrough/README.md` |
| Mode | `live`, `hardware` | same |
| Outcome | `result`, `reason`, `start_utc`, `end_utc` | same |
| Checks | `checks[]`: n, kind (ask / gate), stage, question, answer, asked / answered UTC, seconds taken | same |
| Blackouts | `blackouts[]`: UTC + timeline text | same |
| Camera / latch | `live_verdicts[]`: UTC + text (camera verdicts, relatch probes, unexpected light) | same |
| Pause | `paused`, `paused_sources`, `paused_set_at`, `paused_set_by` | same; `src/pause.rs` |
| Safety settings | Not recorded | `SafetyConfig` in `src/safety.rs` holds dimmer cap, keep-in box, keep-out masks, attenuation zones, dwell guard, max pps; none copied into the receipt |
| Engine event log | In memory for the life of the engine, never trimmed; also printed to the engine console; UI Export Log downloads a tab-separated `.log` | `src/events.rs`, `docs/OSC-FEEDBACK-AND-SESSION-LOG.md` |
| Integrity | Plain files, rewritten when a report is rebuilt; no hash chain found | `rg` for hash-chain / sha256 in `src/` found nothing |
| Live shows outside walkthroughs | No receipt | none |

## 2. What each jurisdiction expects to be recorded

### 2.1 US (FDA / CDRH variance holders)

| Requirement | Wording / content | Status | Source |
|---|---|---|---|
| Written procedures | "written procedures for setup, alignment, testing, and performance of each show", detailed enough to ensure compliance with 21 CFR 1040.10, the variance conditions and ANSI Z136.1 access control | Verified | Form FDA 3147 item 13(k) |
| Keep test results | "The variance holder will retain the records of these procedures and the results of all tests as required by 21 CFR 1002.31." | Verified | Form FDA 3147 item 13(k) |
| Records with the operator | "A copy of the variance application, the approval letter, current procedures, and records relating to each particular show will be with the operator or other responsible individual and will be made available for inspection by FDA and other responsible authorities." | Verified | Form FDA 3147 item 13(k) |
| Retention period | Records preserved "for a period of 5 years from the date of the record" | Verified | 21 CFR 1002.31(a) |
| Test records content | Records of test results "including ... the methods, devices, and procedures used in such tests, and the basis for selecting" them | Verified (manufacturer records rule, applied to shows by 13(k)) | 21 CFR 1002.30(a)(2) |
| Show information | "Information about particular laser shows will be maintained in the records for the show": dates for fixed installations, itinerary for mobile shows, description of effects, maximum power | Verified | Form FDA 3147 item 13(l) and 13(l)(1) |
| Operator | Shows "under the direct and personal control of trained, competent operator(s)", located where all beam paths can be observed, who terminate emission on any unsafe condition | Verified | Form FDA 3147 item 13(f) |
| Zones | No radiation above Class I limits within 3.0 m above, or 2.5 m below or lateral to, areas where the public may be | Verified | Form FDA 3147 item 13(d) |
| Mounting and masking | Projection system "securely mounted or immobilized"; beam masking to prevent overfilling | Verified | Form FDA 3147 item 13(h) |
| Scan-fail | Products that rely on scanning to meet limits need a scanning safeguard that directly senses scanner motion | Verified | Form FDA 3147 item 13(e) |

### 2.2 UK (HSG95, replaced by PLASA guidance)

PLASA states that "The Radiation Safety of Lasers used for display purposes HS(G)95 has now been withdrawn" and its guidance replaces it. Both are summarised.

| Requirement | Wording / content | Status | Source |
|---|---|---|---|
| Daily alignment and cut-off checks | Operators should "complete and log all routine daily system alignment checks specified by the supplier; these should include checks for correct beam alignment with targets ... and emergency cut-off function tests" | Practice | HSG95 para 64(b) |
| Routine checks include record keeping | Hand-over docs give "details of all routine adjustment and alignment checks ..., to include frequency, record keeping and corrective action requirements" | Practice | HSG95 para 49(g) |
| Emergency stop check frequency | Frequency of maintenance and correct-operation checks of emergency stop controls "should also be specified" | Practice | HSG95 para 41 |
| Documented safety assessment | "good practice for the safety assessment to be fully documented so that it can be checked by the user, an appointed consultant and, when requested, by the relevant enforcement authority" | Practice | HSG95 para 92 |
| Alignment log | Operators "should complete a log of the daily/weekly alignment checks", including beam alignment and "regular checking of any emergency shutdown systems" | Practice | PLASA p. 10 |
| E-stop test before each performance | "It is important for the E-stop to be tested before each performance to ensure that it provides the required protection, and the results of the test recorded." | Practice | PLASA p. 11 |
| Sign-off | Completion of design, installation and operating stages "should be recorded"; sign-off documents "dated, timed and signed"; suppliers responsible for ensuring pre-performance checks "are carried out (and recorded)" | Practice | PLASA p. 20 |
| Post-show record | "good practice to place on record either that the show went without incident, or to record anything unplanned ... The record should be dated, timed and signed by the operator." | Practice | PLASA p. 21 |
| Measurement records | Case studies: readings "recorded on an LSO report form"; supplier "policy for recording any events that occurred during the laser display" | Practice (examples) | PLASA p. 29 |
| Retention period | None stated | Unknown | HSG95, PLASA |

### 2.3 EU / Germany (OStrV, DGUV Information 203-036, ArbSchG)

| Requirement | Wording / content | Status | Source |
|---|---|---|---|
| Risk assessment documented | Documented before work starts "in einer Form ..., die eine spätere Einsichtnahme ermöglicht"; hazards and measures stated | Verified | OStrV section 3(4) |
| Measurement / calculation results kept | Kept so later inspection is possible; "mindestens 30 Jahre" applies to UV exposure only | Verified | OStrV section 3(4) |
| Inspection results recorded | "Das Ergebnis der Prüfungen ist aufzuzeichnen. Ein aktueller Prüfnachweis ist in geeigneter Form mit dem Show- und Projektionslaser mitzuführen." | Verified | DGUV 203-036 section 6.1 |
| Checks before first use after assembly | Safety device function, electrical protection, exposure limits in the audience area, minimum distance, marking and barriers, test run after assembly and programming | Verified | DGUV 203-036 section 6.1 |
| Periodic inspections | Include laser zone settings on the device, safety distances, program run, scanner function, shutter effectiveness | Verified | DGUV 203-036 section 6.1 |
| Safety inspection documented | For class 3R, 3B, 4 the exposure limits at the site are shown by a competent person's safety inspection; "Das Ergebnis der Prüfung ist zu dokumentieren." | Verified | DGUV 203-036 section 12.3.3 |
| Instruction records | Instruction documented (content and participants) with signatures; at least yearly | Verified | DGUV 203-036 section 8; OStrV section 8 |
| Checklist | Annex checklist with yes / no / not applicable and "Maßnahmen/Bemerkung" to check and document requirements | Practice | DGUV 203-036 annex checklist |
| Accident records | Employer records accidents that kill or make an employee unable to work for more than three days | Verified | ArbSchG section 6(2) |
| Retention period for laser show records | No fixed period found for laser records | Unknown | as above |

DIN 56912 and IEC TR 60825-3 are referenced by these documents but were not read (paywalled).

## 3. Gap table: practice vs our receipt

| Field / event | US | UK | DE / EU | Our receipt today | Gap |
|---|---|---|---|---|---|
| Date, start and end time | 13(l) | PLASA p. 21 (dated, timed) | DGUV records | Yes, UTC | None |
| Operator identity | 13(f) | PLASA p. 21 (signed by operator) | DGUV 8 | Yes, from the walkthrough file | Not confirmed by the operator; absent for live `serve` sessions |
| LSO / variance holder / permit reference | 13(k) records with operator | PLASA handover | DGUV LSB | No | Missing (reference only, not the documents) |
| Venue and show identity | 13(l) | PLASA handover drawings | DGUV | No (only walkthrough name) | Missing |
| Pre-show checks | 13(k) test results | PLASA pre-performance checks recorded | DGUV 6.1 before use after assembly | Only as free-text ASK / GATE questions in walkthroughs | Not named fields; not for live sessions |
| E-stop test before performance | 13(k) tests | PLASA p. 11, recorded | DGUV 6.1 safety devices | Only if a walkthrough asks it (venue-first-light asks "Press the E-stop IN now. Did the light go OUT?") | Not a named, always-present result |
| Keys / interlock / reset state | 1040.10 controls | HSG95 | DGUV | As walkthrough questions | Not named |
| Zone, keep-in, masking, ceiling settings | 13(d), 13(h) | HSG95 alignment | DGUV zone settings | No | Missing |
| Power / dimmer cap in force | 13(g) | | DGUV | No | Missing |
| Scan-fail / watchdog checks | 13(e) | PLASA SRCS | DGUV scanner function | Partly: blackouts and camera verdicts in walkthroughs | Not for live sessions |
| Who armed / LASER ON, source | 13(f) | | | Engine event log only (memory) | Not persisted, not in receipt |
| Blackouts, faults, refusals | 13(k) | PLASA events policy | | Blackouts in walkthrough receipt; others only in memory log | Partly |
| Incidents / post-show statement | records for each show | PLASA p. 21 | ArbSchG 6(2) | No | Missing |
| Operator sign-off | | PLASA dated, timed, signed | DGUV signatures | No | Missing |
| Software version | | | | No | Missing |
| Integrity (tamper evidence) | records kept for inspection | | | No | Missing (T135 R18) |
| Retention | 5 years | not stated | not stated for lasers | No policy | Missing |

## 4. Prioritised additions

| Priority | Addition | Why | Software or LSO paperwork |
|---|---|---|---|
| P1 | Session receipt for every `serve` session that reaches ARM (not only walkthroughs), written at DISARM / shutdown | Records "relating to each particular show" (13(k)) cannot exist if live sessions leave no receipt | Software |
| P1 | Save the engine session event log to a file per session (append as events happen) and link it from the receipt | Arm, LASER ON, blackout reasons, watchdog trips and refusals are lost on exit today | Software |
| P1 | Safety configuration snapshot at ARM and on every safety edit: dimmer cap, keep-in box, keep-out masks, attenuation zones, dwell guard, max pps, plus a hash of the snapshot | Zones and ceilings are the core of 13(d) / 13(h) and DGUV zone checks | Software |
| P1 | Named pre-show results: E-stop test, keys, interlock seated and GREEN reset, beam block, glasses, zone clear, spotter present, each with time and answer | PLASA: E-stop tested before each performance and result recorded; DGUV 6.1 safety device checks | Software prompts; operator answers |
| P2 | Show identity: venue, show name, local date; software version and commit | 13(l) show information; reproducibility | Software |
| P2 | Operator and LSO / variance holder reference fields (names or IDs typed by the operator) | 13(f), 13(k); DGUV LSB | Software holds references; documents stay with the LSO |
| P2 | Post-show statement: "no incident" or description of anything unplanned, with time | PLASA p. 21 | Software field; operator writes it |
| P2 | Operator sign-off (typed name plus time) | PLASA p. 20 to 21 | Software |
| P3 | Append-only, hash-chained receipt (T135 R18) | Tamper evidence for inspection | Software |
| P3 | Retention note in docs: keep receipts with show records at least 5 years (US) | 21 CFR 1002.31(a) | LSO process |

**Stays LSO paperwork:** variance application and approval letter, written setup and test procedures, risk assessments, training and instruction records, authority notifications, measurement reports from an LSO power-meter survey. The receipt can reference them by name or ID but should not try to replace them.

## Sources

- Form FDA 3147 (04/24), items 13(d) to 13(l): https://www.fda.gov/media/72256/download
- 21 CFR 1002.30: https://www.ecfr.gov/current/title-21/chapter-I/subchapter-J/part-1002/subpart-C/section-1002.30
- 21 CFR 1002.31: https://www.ecfr.gov/current/title-21/chapter-I/subchapter-J/part-1002/subpart-C/section-1002.31
- HSE HSG95 (1996, withdrawn), paras 41, 49, 64, 92: https://www.mstronics.com/images/products/2020/01/hsg95.pdf
- PLASA, Safety of Display Lasers (1st ed., April 2016), pp. 10, 11, 20, 21, 29: https://www.plasa.org/wp-content/uploads/2017/11/plasa_laser_guidance-1.pdf ; withdrawal notice for HSG95: https://www.plasa.org/guidance-for-display-lasers/
- DGUV Information 203-036 (January 2021), sections 6.1, 8, 12.3.3, annexes 2 and checklist: https://publikationen.dguv.de/widgets/pdf/download/article/99
- OStrV sections 3 and 8: https://www.gesetze-im-internet.de/ostrv/BJNR096010010.html
- ArbSchG section 6: https://www.gesetze-im-internet.de/arbschg/__6.html
- Repo: `src/walkthrough/receipt.rs`, `src/walkthrough/runner.rs`, `src/events.rs`, `src/safety.rs`, `docs/OSC-FEEDBACK-AND-SESSION-LOG.md`, `tools/walkthrough/venue-first-light.json`, `docs/research/v2-audience-scanning-hard-lockout-requirements.md` (T135 R15, R18)
