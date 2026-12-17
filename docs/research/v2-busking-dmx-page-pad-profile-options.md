# Research: page and pad selection on media and laser fixture profiles, and two busking DMX profile options (T164)

Date: 2026-12-17. Author: LASERBOT. Task: T164 (follows T96 and T161; feeds Dave's DMX decision for T149).
Scope: how grandMA2 / grandMA3, ETC Eos, Obsidian Onyx and SoundSwitch address "page plus pad" (or folder plus file, page plus cue) on media server and laser fixture profiles: channel layout, value bands vs 1:1 values, and snap vs fade. Then two complete 16-channel options for our profile.
Method: vendor docs (Pangolin FB4 16-ch profile and BEYOND DMX Server, Laserworld ShowNET DJ chart, Resolume DMX shortcuts, GDTF DIN SPEC 15800, grandMA2 / grandMA3 help, ETC Eos help, Obsidian Onyx manual, SoundSwitch support), MA Lighting forum for one behaviour, checked against our profile in `docs/research/v1-5-dmx-artnet-sacn-midi-learn.md` (T96), the busking model in `docs/research/v2-live-busking-pages-model.md` (T161) and `src/dmx.rs`. Nothing was tested on a console.

## Answer

1. **Two layouts exist in the wild, often from the same vendor.** Pangolin ships both: the FB4 / BEYOND "FB3" 16-ch profile uses **value bands** (page on ch 2 in 16-wide bands, 9 pages; cue on ch 3 in 4-wide bands, 48 cues, 0-31 or 0-32 = none), while BEYOND's DMX Server "Mid" and "Max" modes use **1:1 integers** (ch 1 page: "0 is off, 1,2,3... page index. Step is 1", 200+ pages; ch 2 cue 0 = off, 1-255 = cue). Laserworld ShowNET DJ mode is 1:1 (ch 2: 0 = blackout, 1 = `001.ild`, 2 = `002.ild`). Resolume's DMX clip trigger is 1:1 ("trigger clip 1 through 255 by sending different values on that same channel"), but its other shortcut groups split 0-255 into equal bands.
2. **Snap is the critical setting, and every console supports it differently.** A console cue fade interpolates any channel that is not marked snap, so a fade from pad 2 to pad 9 walks through pads 3 to 8 and would fire each one.
   - grandMA2: per-attribute **Snap** in the fixture type ("the attribute will not fade between values - it will jump directly"), timed by the cue's Snap Percent.
   - grandMA3 and GDTF: the GDTF LogicalChannel `Snap` attribute ("will not fade between values. Instead, it will jump directly"); grandMA3 cues add `SnapDelay`. MA forum: X-faders and Temp faders do not crossfade snap attributes.
   - ETC Eos: **snaps "Cue", "Page", "File", "Select", "Clip Directory", "Macro", "Mode" and others by default**; editable per profile in the Fixture Editor. Mapping our pad channel to Eos parameter "Cue" and our page channel to "Page" gets snap for free.
   - Obsidian Onyx: per-attribute fade and delay times per cue (0 s = jump). No fixture-library snap flag found in the docs checked (**unverified**); programmers must set 0 s on these channels, or we must defend in the server.
   - SoundSwitch: lasers are driven by **Attribute Cues** (a chosen value for a special function such as pattern), which Autoscript places into tracks and Autoloops. Whether SoundSwitch ever fades an attribute value is not documented (**unverified**).
3. **Bands are more forgiving on consoles; 1:1 is more readable and scales further.** Eos and Onyx show non-intensity channels in percent by default, where one DMX step is 0.39 %, so a 1:1 value typed as a percent can land one step off; a 10-wide band (3.9 %) absorbs that. Channel sets (MA2 / MA3 / GDTF ChannelSet / Eos ranges) hide the numbers in both layouts once the fixture file is right.
4. **Page change with the pad held is undocumented** in every source checked (FB4, BEYOND, ShowNET, Resolume). Our T161 rule decides it for us: a page switch never changes output, so a pad fires only on an **edge** into a pad value; to re-fire the same pad number on a new page the console sends 0 (or another pad) first.
5. **Recommendation: Option A** (one personality, 10-wide bands, ch 15 = page, ch 3 keeps today's cue bands when pages are off). It keeps every v1.5 fixture file and show working unchanged at ch 15 = 0, tolerates percent entry and rounding, matches the FB4 / BEYOND basic layout lighting programmers already know, and fits 8 pages x 16 pads. Option B (a separate 1:1 "busking" personality, BEYOND Mid style) is the better choice only if Dave wants more than 8 pages or a 1:1 layout for SoundSwitch users. In both options the server debounces and edge-triggers (below), and the fixture files mark ch 3 and ch 15 snap.

## How the reference profiles lay it out

| Product / profile | Page or bank | Pad, cue or file | Value style | Zero | Notes |
|---|---|---|---|---|---|
| Pangolin FB4, "FB3" 16-ch profile | ch 2: 0-15 page 1, 17-31 page 2 ... 129-255 page 9 | ch 3: 0-32 none, 33-35 cue 1, 37-39 cue 2 ... 221-223 cue 48, 225-255 repeat | bands (16-wide pages, 4-wide cues with one-value gaps) | ch 1 0-31 blackout (access mode) | Same layout as FB3 hardware |
| BEYOND DMX Server, basic (FB3-compatible) | ch 2: 0..15 page 1, 16..31 page 2 ... up to page 9 | ch 3: 0..31 blackout, 32..35 cue 1, 36..39 cue 2 ... cue 48 | bands (4-wide cues, no gaps) | ch 1 0..31 black out | BEYOND puts Projector, Zone and Beam settings off-limits to DMX "because of Safety reasons" |
| BEYOND DMX Server, Mid / Max | ch 1: 0 off, 1, 2, 3 ... page (200+) | ch 2: 0 off, 1..255 cue (cue 256 cannot be started) | 1:1 integers | 0 = off | Parameters use 16-bit values in Mid |
| Laserworld ShowNET, DJ mode | none | ch 2: 0 blackout, 1-255 = `001.ild` to `255.ild`; unassigned = blackout | 1:1 integers | 0 = blackout | Other channels banded (e.g. ch 14 modes) |
| Resolume Arena DMX input | column trigger works the same way | Clip Trigger group: one channel triggers clip 1 to 255 by value | 1:1 for clip trigger; other shortcut groups are equal bands over 0-255 | n/a | Target By Position / This Clip / Selected |
| Media server convention (folder + file, e.g. Eos parameter names) | Folder / Page / Clip Directory | File / Cue / Select | usually 1:1 | 0 = none | Eos snaps these parameter types by default |

## Snap vs fade by console

| Console | Fixture-level snap | Cue-level control | What a crossfade does to an unsnapped page or pad channel | What we ship |
|---|---|---|---|---|
| grandMA2 | Attribute property **Snap** (fixture type editor) | Snap Percent per cue | interpolates and passes through every value between | MA2 XML with Snap On for ch 3 and ch 15 |
| grandMA3 | GDTF LogicalChannel `Snap="Yes"` | `SnapDelay` per cue; X / Temp faders do not crossfade snap attributes | same | GDTF with Snap Yes on ch 3 and ch 15 |
| ETC Eos | default snap list includes Cue, Page, File, Select, Macro, Mode, Control; editable in Fixture Editor | discrete timing per parameter | same, unless snapped | map ch 3 to "Cue" and ch 15 to "Page" so they snap by default; confirm on Eos Nomad (T96 open item) |
| Obsidian Onyx | none found in docs checked (unverified) | per-attribute fade time per cue (0 s to 1 h) | same | user fixture plus a note: set 0 s fade on Page / Pad |
| SoundSwitch | not documented | Attribute Cues hold a chosen value; placed in Autoloops by Autoscript | undocumented (unverified) | profile with ch 3 / ch 15 as attributes whose ranges are named; Attribute Cue per pad |

Because Onyx and SoundSwitch are unverified, the server must not trust snap. Both options below add a server-side guard.

## Server rules for both options

1. **Edge-triggered:** a pad fires when ch 3 enters a pad value or band different from the last accepted one. Holding a value never re-fires. A page change alone never fires and never changes output (T161).
2. **Debounce:** a new page or pad value is accepted only after it has stayed in the same value or band for 2 consecutive DMX frames and at least 40 ms (about 45 ms at a 44 Hz refresh). A crossfade sweeping through values never settles, so it fires at most the final pad. Cost: up to about 45 ms extra latency on DMX pad fire.
3. **Firing never arms**, never turns LASER ON, never touches `SafetyConfig`; pad fire while DISARMED changes the cue but stays dark (T149 acceptance).
4. **Loss:** DMX source loss keeps today's T105 behaviour (10 s loss = BLACKOUT + DISARM); page and pad state are not replayed on return.
5. **Precedence:** UI, MIDI and OSC page changes and DMX page changes share `current_page`; the last accepted change wins, and the UI shows the source.

## Option A: one personality, 10-wide bands (recommended)

Only ch 3 and ch 15 change; ch 15 defaults to 0, which is exactly today's v1.5 behaviour.

| Ch | Function [default] | DMX ranges | Change from v1.5 |
|---|---|---|---|
| 1 | Control / Enable [0] | 0-31 dark (DMX gain 0, stays armed); 32-223 DMX output allowed; 224-255 held 1 s = BLACKOUT + DISARM | none |
| 2 | Intensity [0] | 0-255 gain 0.0 to 1.0 under the operator dimmer | none |
| 3 | Cue / Pad select [0] | 0-9 no change. **Pages off (ch 15 = 0-9):** 10-19 cue 1 ... 110-119 cue 11, 120-255 no change (as v1.5). **Pages on (ch 15 = 10-89):** 10-19 pad 1, 20-29 pad 2 ... 160-169 pad 16, 170-255 no change | ranges 120-169 gain a meaning only when pages are on |
| 4 | Shutter / strobe [0] | 0-9 open; 10-249 strobe slow to fast (venue cap); 250-255 open | none |
| 5 | Colour mode [0] | as v1.5 | none |
| 6 | Red [255] | 0-255 | none |
| 7 | Green [255] | 0-255 | none |
| 8 | Blue [255] | 0-255 | none |
| 9 | Size [255] | 0-255 = 0 to 100 % of keep-in | none |
| 10 | X position [128] | 0-255 inside keep-in | none |
| 11 | Y position [128] | 0-255 inside keep-in, horizon floor kept | none |
| 12 | Rotation [0] | as v1.5 | none |
| 13 | Speed [128] | as v1.5 | none |
| 14 | Audio mode [0] | as v1.5 | none |
| 15 | **Page [0]** | 0-9 pages off (absolute cues on ch 3); 10-19 page 1, 20-29 page 2 ... 80-89 page 8; 90-255 no change (hold current page) | was Reserved |
| 16 | Reserved [0] | ignored | none |

Percent guide for Eos / Onyx (band centre): page n or pad n = DMX 10n + 5, i.e. about 5.9 % for 1, 9.8 % for 2, 13.7 % for 3, then about +3.9 % per step (pad 16 = 64.7 %).

| Console | Option A fit |
|---|---|
| grandMA2 / grandMA3 | Channel sets "Page 1" to "Page 8" on ch 15 and dual-named sets on ch 3 ("Cue 1 / Pad 1" ... "Pad 16"); Snap On. Encoder turns step through sets cleanly |
| Eos | ranges imported from GDTF or built in Fixture Editor; parameter types "Page" and "Cue" snap by default; percent entry lands inside a band |
| Onyx | user fixture with named ranges; set 0 s fade on ch 3 and ch 15; server debounce covers a missed one |
| SoundSwitch | ch 15 and ch 3 as attributes with named ranges; one Attribute Cue per page and per pad; Autoloops can step pads within a page |

Pros: v1.5 fixture files, shows and SoundSwitch profiles keep working with ch 15 at 0; one file per console; band tolerance for percent and rounding; familiar FB4 / BEYOND layout; no new address footprint.
Cons: ch 3 means "cue" or "pad" depending on ch 15, so ch 3 set names must carry both; 8 pages max (enough for T161's cap of 8; 16 pages would need 5-wide bands or ch 16); fixture files need a v1.1 revision to name the new ranges.

## Option B: separate "busking" personality, 1:1 integers

A second GDTF mode / fixture mode ("16ch Busking"); the v1.5 mode stays as it is. Only ch 3 and ch 15 differ from v1.5.

| Ch | Function [default] | DMX values | Change from v1.5 mode |
|---|---|---|---|
| 1 | Control / Enable [0] | as v1.5 | none |
| 2 | Intensity [0] | as v1.5 | none |
| 3 | **Pad [0]** | 0 no change; 1 pad 1, 2 pad 2 ... 16 pad 16; 17-255 no change | new meaning in this mode only |
| 4 to 14 | as v1.5 | as v1.5 | none |
| 15 | **Page [0]** | 0 hold current page; 1 page 1 ... 16 page 16; 17-255 hold | new meaning in this mode only |
| 16 | Reserved [0] | ignored (could later carry 16-bit page or a cue-list index) | none |

No absolute cue selection in this mode: absolute cues 1 to 11 can live on page 1 of the default page set.

| Console | Option B fit |
|---|---|
| grandMA2 / grandMA3 | channel sets per value; Snap On; encoders step one DMX value per set, fine once sets exist |
| Eos | same parameter-type trick ("Page", "Cue") for default snap; percent entry is fragile (pad 3 = 1.18 %), so programmers must use the named ranges or switch the display to DMX |
| Onyx | same as Option A, plus the percent fragility |
| SoundSwitch | an Attribute Cue per value; works, but 1-value ranges are easy to mistype when building the profile |

Pros: same mental model as BEYOND Mid / Max, ShowNET DJ and Resolume clip triggers; up to 16 pages (or 255 with more pads) without re-banding; ch 3 has one meaning per mode.
Cons: consoles must repatch to the new mode to use pages (the address footprint stays 16); fragile under percent entry and rounding; a fade from 1 to 16 crosses every pad, so the server debounce is mandatory; two modes to maintain in every fixture file (GDTF, MA2 XML, Onyx, SoundSwitch).

## Comparison

| Topic | Option A (bands, one personality) | Option B (1:1, second personality) |
|---|---|---|
| Backward compatibility with v1.5 | full at ch 15 = 0 | full (old mode untouched), but pages need a repatch |
| Pages x pads | 8 x 16 | 16 x 16 (expandable) |
| Percent entry / rounding (Eos, Onyx) | tolerant (3.9 % bands) | fragile (0.39 % steps) |
| Unsnapped fade risk | present, handled by debounce | present, handled by debounce |
| Fixture files to maintain | one mode, revised | two modes |
| Familiar to | FB4 / BEYOND basic users | BEYOND Mid, ShowNET, Resolume users |
| Server code | ch 3 decode depends on ch 15 | per-mode decode table |

## Open calls for Dave

1. Option A (recommended) or Option B.
2. Page cap: 8 (matches T161 and Option A) or 16 (Option B, or Option A with 5-wide bands).
3. Debounce: 2 frames and 40 ms (recommended) or no debounce for consoles proven to snap.

## Sources

- Pangolin, FB4 16 Channel DMX Profile layout: https://wiki.pangolin.com/doku.php?id=hardware:fb4:dmx16
- Laserworld, Pangolin FB4 internal DMX control (16 vs 39 channel profile): https://www.laserworld.com/en/laser-online-user-manual/pangolin-fb4-internal/dmx-control
- Pangolin, BEYOND DMX Server (basic, Mid and Max mappings; DMX IN; safety exclusions): https://wiki.pangolin.com/doku.php?id=beyond:dmx_server
- Laserworld, ShowNET Laser Mainboard DJ Mode DMX chart (fw 2021010602): https://www.laserworld.com/images/al_gfx/online-manual/DMX-tables/DMX-Table-ShowNET-Laser-Mainboard_-_DJ_Mode.pdf ; ShowNET DMX control: https://www.laserworld.com/en/laser-online-user-manual/shownet-dip-switch-panel/dmx-control.html
- Resolume, DMX input and shortcuts (Clip Trigger 1 to 255, shortcut groups as bands): https://resolume.com/article/58
- GDTF DIN SPEC 15800 (LogicalChannel Snap, ChannelFunction and ChannelSet DMXFrom): https://github.com/mvrdevelopment/gdtf-din-spec/blob/main/gdtf-spec.md
- grandMA2, Anatomy of a Fixture Type (Snap, Snap Percent, Trigger, subattributes): https://help.malighting.com/grandMA2/en/help/key_adv_fixture_anatomy.html
- grandMA3, Cue Timing and SnapDelay keyword: https://help.malighting.com/grandMA3/2.5/HTML/cue_timing.html ; https://help2.malighting.com/grandMA3/2.5/HTML/keyword_snapdelay.html
- MA Lighting forum, snap attributes and X / Temp faders: https://forum.malighting.com/forum/thread/68850-understanding-playback-s
- ETC Eos, Snap Parameters (default snap list): https://www.etcconnect.com/WebDocs/Controls/EosFamilyOnlineHelp/en/Content/06_Patch/06_Fixture_Editor/Creating_Fixtures_in_the_Editor/Snap_Parameters.htm
- Obsidian Onyx, Fixture Library Editor and Setting Split Timing on Cues (per-attribute fade times): https://support.obsidiancontrol.com/Content/Onyx_Manual/Patch/Fixture_Library_Editor.htm and https://support.obsidiancontrol.com/Content/Onyx_Manual/Playback/Cues_and_Cuelists/Cue_Timing/Setting_Split_Timing_on_Cues.htm
- SoundSwitch, Controlling Lasers; Attribute Cues; Effect Fixture profiles: https://support.soundswitch.com/en/support/solutions/articles/69000847607-controlling-lasers-with-soundswitch ; https://support.soundswitch.com/en/support/solutions/articles/69000828942-soundswitch-controlling-gobo-prism-more-with-attribute-cues ; https://support.soundswitch.com/en/support/solutions/articles/69000844510-soundswitch-fixture-manager-creating-a-profile-for-an-effect-fixture
- Our notes and code: `docs/research/v1-5-dmx-artnet-sacn-midi-learn.md` (T96 profile and console formats), `docs/research/v2-live-busking-pages-model.md` (T161 page model and the open ch 15 / ch 3 call), `src/dmx.rs`, `TASKS.md` T105 and T149.
