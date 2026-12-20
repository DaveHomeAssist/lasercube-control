# Console restyle: mockup mapping (2026-12-20)

Dave's five mockups ("Laser Link" inspector 1-3 and the "Photonic" timeline view 4-5) are the visual reference for the operator console. They are not a feature list: they show controls the Gen 1 USB engine does not have. This page marks each element:

- **Keep**: the engine has it, so it gets the mockup's look.
- **Adapt**: the mockup's idea maps to an existing control, which is restyled in its place.
- **Drop**: no engine support, or it would break a project rule. The reason is given.

The work is grounded in three sources:
- the 12-20 UI audit (tablet layout first, then the Forge bugs, Live and Forge naming, and Blackout red in both themes),
- the show timeline spec v1 (local commit `56427c9`, not pulled in here; the rack must take its fourth tab, Timeline, between Clips and Forge),
- the 12-20 project audit.

## Look and layout

| Mockup element | Verdict | How or why |
|---|---|---|
| Collapsible section cards with uppercase headers and a chevron | Keep | Colour balance, Geometry and Keep-out masks are already `<details>`; they become cards with a chevron |
| Uppercase small section labels | Keep | Pane titles become small uppercase labels, which frees height in the rack |
| Value readout beside each slider | Keep | Existing readouts are styled as boxed mono chips |
| Minus and plus steppers and a reset on every slider row | Drop | Arrow keys already step a focused slider, and per-group Reset buttons exist. Three extra buttons per row would not fit the 400 px rack |
| Cyan as the single accent | Adapt | The console colours by mode: green for Live, blue for Forge, purple for Blind. That tells the operator the mode at a glance, so the mode colour stays the accent |
| Header status chips (USB, kpps, points/frame, ring buffer, watchdog) | Adapt | Header telemetry (Output, Frame rate, Watchdog, Link, Lock) becomes chips. Points/frame and the ring buffer stay in Diagnostics, where they have meters |
| DISARMED / ARMED / LASER ON segmented strip | Adapt | Arm and Laser on stay the two-step buttons in the dock. The header state pill gets smaller (audit item 9) and keeps the same three states |
| BLACKOUT, full-width red, labelled "Space / Esc" | Keep | Same red in both themes (audit item 8): a dedicated stop red with white text. LASER ON keeps its magenta |
| BLACKOUT also in the header (mockups 4-5) | Drop | One Blackout in one fixed place, bottom right. Two copies split the operator's muscle memory |
| Master dimmer in the header (mockups 4-5) | Drop | One control per value: it stays in Output filter |
| Three columns: preview, centre tabs, log feed | Adapt | Keep two columns (stage and rack) so the timeline lane's tab layout still fits. The session log stays in the rack. The two-column layout now holds down to tablet landscape (audit items 1-2) |
| "CONNECTED: Projector 1" chip | Adapt | The unit pill (Simulator, or the cube's serial) |
| "PENDING CHANGES, Live Output Paused" with Discard and Apply to Live | Adapt | This is Blind's staged-edits bar. It keeps Blind's purple, because amber means Armed |

## Tabs

| Mockup tab | Verdict | How or why |
|---|---|---|
| Cues / Cue Grid | Keep | Cues tab |
| Timeline (mockups 4-5) | Keep, other lane | Built in `56427c9` (rack tab between Clips and Forge, transport, strip, entry table). This restyle uses the same tokens and tab classes that `timeline.css` relies on (`--mode`, `--s2`, `.tab`, `.shell .section button`), so the branch lands without restyling |
| Geometry, Color & Beam, Safety & Log as tabs | Adapt | They are the Output filter dock's cards, which stay visible beside every tab. Moving them into tabs would hide the keep-in during a show |
| Overview | Drop | No content the header and Diagnostics don't already show |
| Output Zones, zone tracks | Drop | The engine has one output zone. Multi-zone is not built |
| DMX / ArtNet | Drop as a tab | DMX receive is configured on the command line (`--dmx-bind`). A read-only status could go in Diagnostics later |
| Audio waveform track | Drop | No audio-file timeline. Audio-to-scene beat input is a separate feature (T113) |

## Geometry (mockup 1)

| Element | Verdict | How or why |
|---|---|---|
| Flip X, Flip Y | Keep | Existing toggles |
| Constrain proportions | Drop | No engine field. Scale X and Y are set separately |
| Drag corners on preview, Reset keystone, corner readout | Keep | `ksEdit`, `btnKsReset`, `ksRead` |
| Scale X/Y, Offset X/Y | Keep | Existing number fields |
| Rotation Z, Shear | Drop | No engine field |

## Colour and beam (mockup 2)

| Element | Verdict | How or why |
|---|---|---|
| Master intensity | Adapt | Master dimmer |
| Red, Green and Blue trim | Adapt | Colour balance Max % per channel |
| White balance preset | Adapt | Colour balance preset list |
| Modulation response curve | Adapt | Per-channel gamma |
| Minimum blanking threshold | Adapt | Colour balance Min % per channel |
| Scan rate | Keep | Scan rate slider |
| Hardware shutter, safety beam attenuation | Drop | The Gen 1 cube has no shutter or attenuator the USB protocol can drive |
| Colour modes, presets, hue override, saturation | Drop | Colour comes from the cue. No global colour override in the engine |
| Beam divergence and focus | Drop | No motorised optics |
| Blanking on and off delays, point interpolation | Drop | Not exposed by the engine. Blanked jumps and dwell guard are the existing controls |
| Dynamic colour modulation, zone colour mapping | Drop | Not built |

## Safety and log (mockup 3)

| Element | Verdict | How or why |
|---|---|---|
| Watchdog heartbeat | Keep | Header Watchdog chip |
| Hardware E-stop loop and key switch status | Drop | Hardware-only. They cannot be read over USB, which is why Arm shows the E-stop checklist. Showing them would mean showing a state the console can't know |
| Keep-out mask enable, height, margin | Adapt | Keep-in horizon slider, Camera keep-out toggle and the Keep-out masks list. There is no margin field |
| Max scan power (MPE), minimum scan velocity | Adapt | Dwell guard (blanks slow, dwelling points). No MPE computation in the engine |
| Auto-blackout on USB disconnect, require confirmation to arm | Drop as toggles | They are always on. A safety behaviour must not have an off switch |
| Bypass safety interlock | Drop | Never: it contradicts the safety model |
| Scan-fail delay | Drop | The watchdog timeout is fixed in code (1.5 s spec) |
| Audit log with Export | Keep | Session log with Export log |
| Log Clear and Pause | Drop | The session log is the audit trail. Clearing it would lose evidence |
| Show file: Load, Save | Keep | Show file section |
| Export ILDA | Drop | No ILDA writer in the engine |

## Preview (mockups 4-5)

| Element | Verdict | How or why |
|---|---|---|
| FPS and scan chips on the preview | Adapt | Already in the header. Not repeated on the stage |
| Red keep-out overlay on the preview | Drop for now | The scope's drawing is untouched in this pass. Red is Blackout's colour, so a keep-out overlay would be amber |
| Bottom toggles (Blanking, Invert X/Y, Safety mask, Zones) | Adapt | Blanked jumps, Flip X/Y and Camera keep-out in Output filter. Zones are dropped |

## Implementation order

1. Layout: two columns down to tablet landscape, the phone header readable, the preview never cropped (audit items 1-2).
2. Forge: a clear scroll edge so no button looks cut off. Frame rate shows "—" in Forge, where there is no repeating frame (audit items 3-4).
3. Blind: hide the stage watermark over the Blind preview, and make the Blind button legible (audit item 5).
4. Naming: mode-switch messages say Live and Forge, not Show and Burn (audit item 6).
5. Blackout: one stop red in both themes (audit item 8).
6. Controls: one secondary-button style, larger custom checkboxes, and a styled dropdown (audit item 7).
7. Mockup look: cards with chevrons, uppercase section labels, value chips, header chips, a smaller state pill, and a tidier Diagnostics grid (audit item 9).

Kept out of scope: the Codex lanes (video-to-laser, SVG import and Media Picker markup and scripts), the scope's drawing code, and all hardware.
