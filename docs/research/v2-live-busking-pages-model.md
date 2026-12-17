# Research: how LaserOS, BEYOND, QuickShow and Resolume structure live busking pages, and a page/pad model for T149 (T161)

Date: 2026-12-17. Author: LASERBOT. Task: T161 (feeds CLOUD's T149, ROADMAP 5).
Method: vendor docs (Pangolin wiki for QuickShow and BEYOND, Resolume support manual, LaserCube Academy / LaserOS blog), checked against our code: `src/cues.rs` (11 `CuePad`s, one cue plays at a time), `src/server.rs` (`trigger_cue_with_fade`, `/api/cue`, `/api/tempo`), `src/osc.rs` (`/lasercube/cue/<n>`, `/blackout`, `/dimmer`, `/tap`), `src/midi.rs` (learn), `docs/research/v1-5-dmx-artnet-sacn-midi-learn.md` (16-channel profile, ch 3 cue select), `src/ui/index.html` (Space / Esc = BLACKOUT).

## Answer

1. **Everyone separates "which page I am looking at" from "what is playing".** QuickShow and BEYOND page tabs and Resolume decks only change the view; the running cue keeps running until a new pad fires. T149 should copy this: a page switch never changes output.
2. **Pads per page vary widely, and 16 is a sound choice for us.** QuickShow shows 10 x 6 = 60 cues per page (up to 32 pages); BEYOND pages always hold 100 cues with a configurable visible grid (up to 250 pages, "keep the workspace as compact as possible"); Resolume is a free grid of layers x columns per deck; LaserOS has no fixed grid, it assigns hotkeys and APC pads per item. A 4 x 4 page fits a 4 x 4 controller block, a 6 to 10 foot booth read (ROADMAP UX rule) and our viewport-locked UI.
3. **Trigger modes are the same four everywhere, under different names.** Toggle (BEYOND default; Resolume Toggle), Restart / Normal (BEYOND Restart; Resolume default Normal), Flash / momentary (BEYOND Flash, Resolume Piano: plays only while held), and Solo (BEYOND Flash-Solo, One cue vs Multi cue). We already play one cue at a time, so Solo is built in; T149 needs **Go** (Normal) as the default and **Flash** as the one extra mode worth adding; Toggle later.
4. **Fades:** BEYOND has a global Transition button (morph between current and next cue, default morph); Resolume has per-layer transition time and blend. Our per-cue crossfade (`fade_ms`, cap `MAX_CROSSFADE_MS` 10 s) maps cleanly: pad fade = pad override or page default, Flash pads cut.
5. **Safety placement is consistent:** a big always-visible Blackout on a dedicated key (Esc in QuickShow and BEYOND), a separate "Enable Laser Output" button far from the grid (BEYOND), and an explicit "DMX IN" enable button "for safety reasons" (BEYOND). None of them put output enable inside the cue grid. That is exactly the T149 rule: a pad never arms.

## Product comparison

| Aspect | QuickShow | BEYOND | Resolume Arena/Avenue | LaserOS (computer) |
|---|---|---|---|---|
| Grid per page | 10 x 6 = 60 | page of 100, visible size set in Configuration > Grid; 2 grids (main + secondary, can undock) | layers (rows) x columns (clips), per deck | no fixed grid; items in apps, left panel of switches and sliders |
| Pages | up to 32 page tabs, Categories filter tabs | up to 250 pages, tabs or a vertical page bar, Categories | Decks (tabs) | not documented |
| Page switch | click tab, F1-F12 assignable | click tab, F-keys assignable | click deck, shortcut / MIDI | n/a |
| Pad trigger keys | letter keys, unshifted + shifted (6 rows) | same as QuickShow; keyboard can follow main or focused grid | any key or MIDI via Shortcut mode | right-click item > Assign Hotkey (key or APC pad) |
| Trigger modes | (see BEYOND, shared lineage) | Select, Toggle (default), Restart, Flash, Flash-Solo; One cue / Multi cue | Normal (default, retrigger restarts), Toggle, Piano; Column trigger fires a whole column | pad starts the item |
| Launch quantize | beat system, Space taps, Backspace resyncs | "Quantize Clicks" helper; BPM from tap or MIDI Clock | Beat Snap: next beat, bar, 2 bars, 4 bars (per clip or composition) | AutoBPM from audio |
| Transitions | morph | Transition button (morph default, type by right-click) | per-layer transition time + blend; Fader Start | fades via effects |
| Modifiers | Live Control (size, position, rotation, color, speed, brightness) | Live Control per Master / Cue / Zone: position, rotation, size, zoom, colour, visible points, brightness, speed; six FX lines; QuickFX grid with Action sliders | effects, dashboard, Range shortcuts for momentary FX | Global Power, Power, Speed, Zoom, Rotate sliders; colour effects |
| MIDI | virtual MIDI keyboard (Ctrl+Shift+M) | per-cell MIDI learn (cell down + cell up messages), Grid Output LED feedback, surface layers, device profiles (APC40, OHM) | Shortcut mode, Piano option, Invert, Range, Value mode, Target: By Position / Selected / This clip | APC40 MK2 and APC mini MK2 models with pad colours; Link to MIDI Knob |
| Blackout | ESC = ESTOP / blackout; Pause key | Blackout button + ESC (also resets click mode); Pause key | (no laser blackout; Composition Bypass) | Laser button |
| Output enable | separate | "Enable Laser Output", far right of toolbar | n/a | Laser button |
| DMX in | separate settings | "DMX IN" toolbar button to enable or disable DMX control, added for safety | n/a | cube DMX (Pro/Ultra) |

Note on keys: BEYOND and QuickShow use **Space for beat tap**. Our UI uses **Space and Esc for BLACKOUT**. Keep ours (a stray Space must stop light, not tap tempo) and put tap tempo on another key (suggest `T`). Say so in the keys help so Pangolin users are not surprised.

## Recommended page/pad model for T149

### Data model (`.lcc` and `/api/state`)

```
BuskPages {
  pages: Vec<BuskPage>,        // 1..=8 pages (keep it compact, BEYOND's advice); 8 x 16 = 128 pads
  current_page: u8,            // 1-based, in /api/state and saved in .lcc
  active: Option<PadRef>,      // what is playing now (page, pad), may be off the current page
}
BuskPage { id: u8, name: String, default_fade_ms: u32, pads: [Option<BuskPad>; 16] }  // row-major, pad 1 top-left
BuskPad  { cue_id: usize, label: Option<String>, mode: PadMode, fade_ms: Option<u32> }   // references an existing CuePad
enum PadMode { Go /* default: fire, retrigger restarts */, Flash /* while held, release returns to previous cue */, Toggle /* later: second press returns to Blank/Park */ }
```

Rules, in priority order:

| # | Rule | Source pattern | T149 acceptance link |
|---|---|---|---|
| P0-1 | Page switch only changes the view (and which pads the inputs address); output, arm state and the active cue do not change | QuickShow / BEYOND tabs, Resolume decks | "page switch via each input" |
| P0-2 | Pad fire = `trigger_cue_with_fade(source, cue_id, pad.fade_ms or page.default_fade_ms)`; never calls arm, laser_on or touches SafetyConfig | BEYOND output enable is separate | "firing a pad never arms" |
| P0-3 | DISARMED pad fire changes the selected cue and stays dark; pad shows "selected, dark" | (our rule) | "pad fire while DISARMED changes the cue but stays dark" |
| P0-4 | Show an "active" marker on the playing pad, plus a chip "Playing: Page 3 / Pad 6" when it is on another page | Resolume and BEYOND highlight live clips | UI acceptance |
| P0-5 | Existing absolute `/lasercube/cue/<n>` and DMX ch 3 keep working unchanged | backward compatibility | regression |
| P1-1 | Flash mode: press fires with a cut, release returns to the cue that was active before; needs press and release events from every input (MIDI Note On / Note Off or velocity 0, OSC 1.0 / 0.0, UI pointerdown / pointerup) | BEYOND Flash, Resolume Piano, BEYOND cell down / up | |
| P1-2 | MIDI LED feedback per pad: empty / loaded / active / selected-but-dark | BEYOND Grid Output, LaserOS APC pad colours | |
| P1-3 | Tap tempo on `T` with `/2` and `x2` buttons next to BPM | BEYOND and QuickShow BPM, Backspace resync | |
| P2-1 | Beat Snap launch (off by default): next beat or next bar; pad blinks "queued"; Blackout cancels any queued launch | Resolume Beat Snap, BEYOND Quantize Clicks | |
| P2-2 | Back / Swap (previous cue) | BEYOND Back and Swap | |
| P2-3 | Toggle mode | BEYOND default, Resolume Toggle | |

### Input mapping defaults

| Input | Page switch | Pad fire | Notes |
|---|---|---|---|
| UI | tab strip above the 4 x 4 grid, page names | click / touch (pointerdown fires, pointerup releases Flash) | Grid sits below the safety header; ARM and LASER ON stay in the header, never in the grid |
| Keyboard | `F1`-`F8` (QuickShow / BEYOND convention), `PageUp` / `PageDown` prev / next | left-hand block `1 2 3 4 / Q W E R / A S D F / Z X C V` = pads 1-16 on the current page | Space / Esc stay BLACKOUT; no key ever arms; keys ignored while a text field has focus (as today) |
| OSC | `/lasercube/page <int>`, `/lasercube/page/next`, `/lasercube/page/prev` | `/lasercube/pad/<1-16> [float]` page-relative, 1.0 press, 0.0 release (no arg = press) | feedback `/lasercube/status/page`; existing rate limiter applies |
| MIDI | learnable Page Prev / Next / Page n (Program Change n-1 accepted by default, a common console convention) | learn per pad slot (slot = page-relative, so one learned 4 x 4 block serves every page, like Resolume's By Position target) | ARM / LASER ON stay unlearnable (T96); Note Off and velocity 0 both count as release |
| DMX | use reserved ch 15 as page select (0-9 no change, 10-19 page 1 ... 80-89 page 8) | with pages on, ch 3 bands select pad 1-16 on the current page (10-19 pad 1 ... 160-169 pad 16); with pages off, ch 3 keeps today's absolute cue 1-11 | **decision for Dave/MICKEY**: changes the published 16-ch profile (v1.1 of the fixture files); alternative is a separate "pages" DMX personality |
| Stream Deck | via OSC or keyboard | same | MK.2 is 5 x 3 = 15 keys, XL is 8 x 4 = 32: a 4 x 4 page fits the XL with a column spare for page and blackout keys |

### Visual states per pad (readable at 6 to 10 ft)

| State | Look |
|---|---|
| Empty | outline only, no label |
| Loaded | cue colour at low saturation, label |
| Active and emitting | full cue colour, bright border, "LIVE" corner tag |
| Active but dark (DISARMED or dimmer 0) | cue colour hatched or grey, "DARK" tag; the safety header already shows DISARMED |
| Flash held | inverted colours while held |
| Queued (Beat Snap, P2) | blinking border at the beat rate |

Header (unchanged, always visible): BLACKOUT, arm state, LASER ON, master dimmer, BPM. The grid area never contains ARM, LASER ON, Safety editor or mode switches, so a fast tap on the grid cannot reach them.

## Open calls for Dave / MICKEY

1. DMX: extend ch 3 + use ch 15 for pages (changes the fixture files), or keep DMX absolute cues only for v2.0.
2. Flash pads: release returns to the previous cue (recommended) or to Blank / Park.
3. Page count cap: 8 (recommended) or 16.

## Sources

- QuickShow Cue Grid (10 x 6, 32 pages, letter keys, F-key pages): https://wiki.pangolin.com/doku.php?id=quickshow:cue_grid
- QuickShow Keyboard Equivalents (ESC blackout, F1-F12 pages, Space beat, Backspace resync, Ctrl+Shift+M virtual MIDI keyboard): http://wiki.pangolin.com/doku.php?id=quickshow:keyboard_equivalents
- BEYOND Grid Toolbar (Select / Toggle / Restart / Flash / Flash-Solo, Transition, One cue / Multi cue, BPM, Back and Swap, DMX IN, Blackout + ESC, Enable Laser Output): https://wiki.pangolin.com/doku.php?id=beyond:grid_toolbar
- BEYOND Workspace Grids and Pages (100 cues per page, 250 pages, two grids, F-key pages): http://wiki.pangolin.com/doku.php?id=beyond:workspace_grids_and_pages
- BEYOND Live Control (Master / Cue / Zone targets, XYZ and RGB, speed, QuickFX): https://wiki.pangolin.com/doku.php?id=beyond:livecontrol
- BEYOND MIDI settings (cell down / up learn, Grid Output feedback, surface layers, per-grid click mode): https://wiki.pangolin.com/doku.php?id=beyond:midi_settings-new
- Resolume Clips (Column triggering, Beat Snap, Clip Target, Trigger Style Normal / Toggle / Piano, Fader Start, Ignore Column Trigger): https://resolume.com/support/en/clips
- Resolume MIDI shortcuts and keyboard shortcuts (Piano, Invert, Range, Value, Target By Position): https://resolume.com/support/en/midi-shortcuts , https://resolume.com/support/en/keyboard-shortcuts
- Resolume Layers: https://resolume.com/support/en/layers
- LaserCube Academy, LaserOS basics (left panel, hotkeys, APC40 MK2 / APC mini MK2, Link to MIDI Knob): https://wiki.laseros.com/academy/laseros-basics/
- LaserOS blog, music laser show (AutoBPM, MIDI pads): https://www.laseros.com/blog/music-laser-show/
- Our code and notes: `src/cues.rs`, `src/server.rs`, `src/osc.rs`, `src/midi.rs`, `src/ui/index.html`, `docs/research/v1-5-dmx-artnet-sacn-midi-learn.md`, `TASKS.md` T149
