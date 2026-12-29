---
title: Laser Live UI spec
version: 6
date: 2026-12-22
status: current
source: written in the repo from v5 (Claude Doc https://claude.ai/artifact/RGVF5apPyBdizvfNhTu5KL, doc id c484e3bc-ad30-4274-8ec9-f863f74e72b7)
---

> **Current version.** The previous version is
> [Laser Live UI spec v5](laser-live-ui-spec-v5.md) (superseded). A change to
> this spec is a new file (`laser-live-ui-spec-v7.md`) plus a change-log row,
> never an edit to this one.

# Laser Live UI spec v6

Version 6, December 22, 2026. Scope: the Laser Live console (web UI served by the engine, also inside the native Mac and Windows shell). Visual and layout only. No change to safety behavior.

v3 described the console as it is built on `main`: one theme, AV **Stage Slate**, and no Gaffer. It gave a place to the panels v2 left out (Output filter, Show file, Session log) and to the Lock readout, and settled the points where v2 contradicted itself. Decisions behind each change are in [DECISIONS.md](../DECISIONS.md) L22 to L25.

v4 settles four points from Dave's screenshots of December 21: how the mode switch leaves Blind, that questions never freeze the page, what Cube mode shows with no cube, and that the Blind strip never squeezes the Output filter. Decisions: [DECISIONS.md](../DECISIONS.md) L35 and L36.

v5 is the finish pass. Dave sent three screenshots of a pro audio interface control app (mixer, patchbay, customize-channel popover) on December 22 and asked: "Make it look like this". v5 keeps the v4 layout, behavior and safety rules and changes only how the console is drawn: near-black layered panels, glowing controls, a master ring knob, LED meters and a status bar. The new section **Finish (v5)** is the authority where it differs from the Color or Spacing sections below. Decision: [DECISIONS.md](../DECISIONS.md) L38.

v6 puts the controls Dave uses during a show one click away. The new section **Controls in reach (v6)** is the authority where it differs from the text below. Decision: [DECISIONS.md](../DECISIONS.md) L41.

## Controls in reach (v6)

Files: `src/ui/controls.js` and `src/ui/controls.css`. Layout and input only: every edit goes through the same fields, the same in-order queue and the same output filter as before, and Blind stages it like any other edit.

- **Dimmer pinned.** The master dimmer is one row at the top of the settings dock and never scrolls or hides, whichever tab is open.
- **Tabs in the settings dock**, instead of one long scroll with collapsed sections. The last one used is remembered; a tab always opens at its top.

| Tab | Holds |
|---|---|
| Level | Master knob, peak RGB meters, scan rate |
| Geometry | Position pad, Size, Rotate, Flip X and Y, Center, Reset, X/Y trim, keystone |
| Zones | Keep-in horizon, Camera keep-out, Dwell guard, Blanked jumps, keep-out masks |
| Color | Color balance and presets |
| Show | Show file, session log |

- **Position pad.** Drag to place the picture. The middle snaps. Double-click centers. Arrow keys nudge by 0.01, Shift by 0.1. Right on the pad is right in the preview, also when an axis is flipped.
- **Move tool.** The **Move** button on the preview, or the **M** key, turns it on and off; it starts off. While on, dragging the preview places the picture, scrolling sizes it through the Size slider, double-click centers, arrow keys nudge, and a small bar shows size and position with Center and Reset. A keystone corner under the pointer wins. Space and Esc stay Blackout.
- **Phone.** The dimmer and tabs stay under the cues. An open tab takes the cue area until the same tab or a rack tab is tapped.

## Finish (v5)

Reference: the look of a pro audio mixer (near-black hardware panels, lit controls), not its names, logo or text. Laser Live keeps its own name, content and mode colors.

- **Ground and panels (dark theme).** The console overrides the Stage Slate tokens to a near-black set, in `src/ui/finish.css` only: background #08090c, surface #0f1115, surface 2 #15181d, surface 3 #1b1f25, raised #22262d, lines #23272e, strong lines #3a4049. Panels (rack, header, deck, drawer, dock, settings cards) get a top-lit vertical gradient, a 1 px top highlight and a soft drop shadow so they read as layered hardware. The stage well stays the darkest surface. Warm Paper (light) is unchanged.
- **Header.** Slim, 48 px. App name in bold sans with a short glowing dash in the mode color after it (the brand mark). Live, Forge and Blind read as text tabs: the selected tab is white with a 2 px glowing underline in the mode color (Blind keeps its violet striped edge). Pills (state, source) are rounded dark capsules with an inset highlight; Armed and Laser on stay filled amber and magenta. Readouts are recessed dark chips.
- **Buttons.** Chunky dark keys: surface 2 face, a lighter top edge, a 1 px dark bottom edge and a short drop shadow; pressed or engaged keys sink (inset shadow). Labels bold sans. Every button keeps a solid background color under its highlight gradient, so contrast checks read the real face color.
- **Cue pads as channel cards.** Each pad is a small dark card with a 3 px colored accent bar on top, cue number (mono, muted) and name. Accent bars cycle through a fixed six-color palette (crimson, emerald, cyan, electric blue, amber, violet) by pad number, so pads are easy to tell apart; the palette is decorative and never stands for a state. The active pad lights: mode-color border, mode-color glow and a 20% mode fill, as in v4. Empty pads stay dashed.
- **Faders (sliders).** A recessed dark slot with the filled part in the slider's color and a soft glow; the thumb is a small metallic fader cap (light top, dark bottom, a center line). Sliders use the mode color; the master dimmer uses the Laser On magenta, so the dimmer always reads as "light level".
- **Master monitor card.** At the top of the Output filter dock, a card with a large ring knob for the master dimmer: a tick arc, a glowing magenta value arc and a big mono readout (percent) in the middle. Dragging the knob up or down, the wheel, or arrow keys while it has focus set the same `#dimmer` slider and send the same edit, through the same in-order edit queue; the slider stays under it. Beside the knob, three LED segment meters show the peak red, green and blue bytes of the last second (green segments, amber from 70%, red from 90%), read from the Diagnostics Peak RGB readout. They are display only, and read 0 on the simulator because nothing is sent to a cube.
- **Checkboxes.** Small LED keys: dark when off, lit in the mode color with a glow when on.
- **Stage rims.** The Armed and Laser on rims are drawn over the square preview canvas, with a soft outer glow, so the canvas never cuts them.
- **Output bar.** Arm, Laser On and Disarm as chunky keys; engaged Arm glows amber and engaged Laser On glows magenta. Blackout is a large glossy red key with a red glow; its keycaps stay inside. Blackout red and Laser On magenta still never share a color.
- **Banners.** The background-tab warning and other alerts read as a dark banner with a glowing dot (amber for a warning, red for a fault) and the action button on the right.
- **Status bar.** A 24 px bar along the bottom of the window, below the stage, deck and rack: a status dot and the engine state (green while healthy, amber while late, red on fault), then the output state, the source (Simulator or Cube), the link, the lock and the frame rate; the clock on the right. It reads the header readouts and adds no new engine call. To keep the rack pane at its v4 height, the rack tabs are 40 px and the pane's top padding is 8 px. Hidden in popped-out panel windows.
- **Motion.** Lit states fade in over `--fast`; nothing pulses or blinks. Reduced motion is honored.

## Target

Laser Live looks like pro show-control software (grandMA3, ETC Eos, Pangolin Beyond): dense but ordered, big targets for show actions, quiet text for everything else. It is drawn in the AV **Stage Slate** theme (`src/ui/vendor/av-theme.css`, `html[data-av-theme="dark"]`), with Warm Paper as the light theme. There is no other theme and no theme switch beyond Light and Dark.

Acceptance test: an LD who has never seen it can tell within 3 seconds what mode it is in, whether output is live, and where Blackout is.

## What stays

- Two-step Arm then Laser On, Blackout on Space and Esc, Blind never arms.
- A distinct look per mode, an armed frame and a laser-on frame.
- All existing controls and readouts keep working. Some live in the Diagnostics drawer.
- The hardware lock (`PAUSE.json`) is shown, never changed, by the console.

## Layout

Fixed 4-zone grid, 1440 px minimum, scales to 1920 and 2560. Below 1440 the zones stack.

1. **Header, 48 px:** app mark, mode switch (Live, Forge, Blind) as one segmented control, output state pill (Disarmed, Armed, Laser on), source pill (Simulator or Cube), the header readouts, and on the right a Diagnostics button and the clock.
2. **Stage, left, flexible:** the preview canvas fills the zone with 16 px padding. No floating boxes in the middle of the canvas.
3. **Rack, right, 400 px**, top to bottom:
   - **Tabs:** Cues, Clips, Forge. One visible at a time, scrolling inside its own pane.
   - **Settings dock:** under the tabs, at most 40% of the rack height, always reachable whichever tab is open. The master dimmer is pinned at its top, next to the show controls, not in a drawer: it is a safety control and must be one move away. Everything else is in the tabs listed in **Controls in reach (v6)**.
4. **Output bar, bottom of the rack, 144 px, always visible:** Arm, Laser On, Blackout. Never covered by scrolling content. It grows taller only while the Blind strip shows.

There is one header row; no second telemetry row.

## Type

- **Fonts:** DM Sans (`--av-font-ui`, from the theme) for all labels, buttons and titles, sentence case. IBM Plex Mono (`--av-font-mono`) only for readouts, coordinates, timecode and cue numbers, tabular figures. Both are served by the engine from `src/ui/vendor/fonts`; no other font is loaded.
- **Scale:** 11 (meta), 13 (labels), 15 (body and buttons), 20 (section titles), 28 (state pill and Blackout). One exception: the G-code report box is 12 px mono so a full compile report fits the rack width.
- **Letter spacing:** 0 for text. 0.08em only on the short uppercase meta labels above readouts.
- **No all-caps sentences.** Caps only on short meta labels and drawer group headings.

## Color

All chrome colors come from the theme tokens (`--av-*`). Component CSS has no raw hex except `--emit`.

- **Chrome (Stage Slate):** background `--av-bg` #0c1016, surface `--av-surface` #131922, raised `--av-raised` #273342, lines `--av-line` #2d3948, input border `--av-input-border` #6e8196, text `--av-text` #f4f0e8, muted `--av-muted` #b4ac9f. The stage canvas uses the darker stage well.
- **States:**
  - Disarmed: neutral pill, Disarmed watermark on the stage.
  - Armed: amber `--av-warning` #f0c36f, 3 px inset frame on the stage, Arm button filled amber.
  - **Laser on: magenta `--emit` #ff4fd8** (light theme #b0128f), 4 px inset frame, Laser On button filled magenta.
  - Blackout: red `--av-danger` #f08d7d, solid full-width button.
  - Healthy `--av-success` #78c997, Simulator `--av-info` #72b8ff.
  - Readout warnings use amber and faults use red, in place, on the readout cell itself. Armed amber only ever shows as the stage frame, the Arm button and the state pill, so the two never sit in the same place.
- **Laser on and Blackout never share a color.** v2 put both on one red; v3 keeps them apart on purpose: an operator must never confuse "light is going out" with "the stop button".
- **Modes:** Live `--av-success` green, Forge `--av-info` blue, **Blind `--av-purple` violet** #b99be7 with the striped staging frame. There is no orchid anywhere.
- **Light theme:** Warm Paper, through the same tokens, set by the Light button (`data-av-theme="light"`). No raw hex in component CSS, so the light theme comes for free.

## Spacing and shape

- **Spacing:** `--s1` to `--s7` (4, 8, 12, 16, 24, 32, 48).
- **Radius:** the theme's `--av-radius-control` 10 px on controls, `--av-radius-card` 14 px on panels and the drawer, 0 on the stage canvas.
- **Borders:** 1 px `--av-line`, `--av-input-border` on inputs. Dashed only for the Blind staging frame and empty cue pads.
- **Controls:** `--control-sm` 32 px, `--control-md` 44 px (default, also the touch minimum), **56 px (`--pad-h`) for Arm, Laser On and cue pads**, Blackout 72 px.
- **Status dots:** `--dot` 10 px.
- **Motion:** `--fast` 120 ms and `--ease`, honoring reduced motion.

## Header readouts

Five readouts, each a meta label over a mono value:

1. **Output:** points per second.
2. **Frame rate:** frames per second, a 60 s sparkline, and a Flicker pill below 20 Hz.
3. **Watchdog:** heartbeat dot plus OK or Fault.
4. **Link:** Sim, USB or None.
5. **Lock:** the hardware lock from `PAUSE.json`: Sim (the simulator is never locked), Locked or Clear. It stays in the header, not the drawer, because whether the cube can light at all must be visible at a glance.

A readout in warning turns amber and a fault turns red, in place.

## Diagnostics drawer

Everything else lives in the drawer: points per frame, OSC port, zone and dwell, camera, cube output, peak RGB, lit points, mask blanked, live verdict, cube buffer, samples per second, DAC rate, USB connect, multi-DAC list, last USB error. Grouped as Engine, Output, USB and DAC, Inputs. It opens over the stage from the right, `min(360 px, 33% - 32 px)` wide so it never covers the stage center third. A red dot on the Diagnostics button means a hidden readout is in fault.

## Stage

- Canvas fills the zone. Keep-in zone and horizon floor drawn as thin lines, not hatching.
- **Overlays pinned to corners only:** top left view name (Live view, Blind preview); top right wavelength legend and the Light and Keys toggles as one small button group; bottom left coordinates; bottom right status text.
- **Zoom:** the preview is zoomed to the keep-in zone. **Preview the whole field** (Zones tab) shows all of it, and so does editing keystone corners. Lines are at least 1.25 screen pixels.
- **Laser not on:** the selected cue, or the loaded Forge path, is a gray dashed outline, with the state and **not sent** in one line under it. With nothing to draw, a quiet watermark in the center at 40% opacity.
- **Engine not answering:** after about 1 s without an answer, the state readouts say so, the picture goes gray and a red bordered banner names the E-stop. An unconfirmed Blackout or Disarm uses the same banner. Buttons stay enabled.
- **Blind:** the stage shows the staged edit inside a striped **violet** 2 px inset frame. The live output picture-in-picture sits in the bottom right corner at 25% of stage width, labeled Live output, and never covers the center third.

## Rack: Cues

- Even 3-column grid, numbered in order 1 to 12, 56 px pads.
- Pad shows number top left (mono, muted) and name below (15 px). Active cue fills with the mode color at 20% and a 2 px border.
- Empty slots show as dashed outlines with a plus, so the grid never has holes.
- Clip Player is not a cue pad; it lives in the Clips tab.

## Rack: Clips

Load files, file list, Play and Stop, clip rate slider with numeric field, loop toggle. Accepted formats line in muted 11 px text under the Load button.

## Rack: Forge

Burn safety confirmation, spectrum, speed (with the SLOW band), passes, cooldown, job watchdog, framing preview, start and stop, SVG and G-code import. Blocked while Blind is on, with one line saying why.

## Output bar

- Arm and Laser On side by side, 56 px, outlined when available, filled amber (Arm) or magenta (Laser On) when engaged, 40% opacity when disabled.
- Blackout full width below, 72 px, solid red, Space and Esc keycaps inside.
- While Blind has staged edits, a strip at the top of the bar holds Apply to live (violet) and Discard.
- The strip takes its height from the rack pane above, never from the Output filter dock: the Output filter (Camera keep-out included) shows the same in Blind as in Live.

## Behavior the layout relies on

- Edits from sliders and fields go to the engine one at a time, in the order they were made, per setting group (Output filter, Forge job, clip rate). A newer edit replaces a queued older one. While an edit is on its way, the console does not repaint the controls from a state poll, so a control never jumps back to an old value.
- Switching between Live and Forge disarms. Blind never arms and blocks Forge start, framing and resume.
- Live, Forge and Blind are one segmented control. Blind sits on top of Live or Forge: a Live/Forge switch keeps Blind and its staged edits, and the event line says so. Pressing the mode you are already in while Blind is on (Live in Live, Forge in Forge) leaves Blind. With staged edits it asks Apply to live, Discard or Keep editing, with Keep editing focused. A staged edit is never dropped without that choice.
- Every question is an in-page dialog, and Blackout and Disarm keep working while it is open; the rest of the page is off. Never the browser's `confirm()`, `alert()` or `prompt()`: they freeze the page and its heartbeat, and the watchdog blacks out a lit cube while the question is open.
- Watchdog readout: OK while the heartbeat is fresh; a late heartbeat reads amber while Disarmed (it trips nothing) and red only when Armed or Laser on.
- Cube mode with no cube linked: the Link readout says No cube, and its tooltip, the stage message, the Arm tooltip and the Diagnostics USB section say why (the last USB error) and what to do (plug in the cube's USB, press Connect in Diagnostics; it comes up Disarmed). The console never opens USB by itself.
- Blackout is reachable with one click or key from every state, including with Diagnostics open.

## States to screenshot

Live disarmed, Live armed, Live laser on, Forge, Blind with staged edit, Blind while laser on, Blackout, engine fault, USB unplugged, Diagnostics open. Each at 1440 and 1920 wide, on the simulator.

## Done means

- All states above captured on the simulator and reviewed side by side with the earlier screenshots.
- UI acceptance test, cargo test and clippy pass.
- No text under 11 px, no all-caps sentences, no element overlapping the stage center third.
- Blackout reachable with one click or key from every state.

## Change log

Every revision bumps the version in the title and adds a row here, newest first.

| Version | Date | Change |
|---|---|---|
| v6.3 | Dec 29, 2026 | Armed reminder: time armed with the laser off next to the state pill, and a banner after 5 minutes with Disarm and Keep armed; it never changes the output (T280). Rotate: slider and number in Geometry, turn buttons in the Move bar (T281). On a phone, banners sit under both header rows. |
| v6.2 | Dec 24, 2026 | Dimmer eases over half a second on a far click (Dave agreed); the wheel never changes a slider or number (T274). |
| v6.1 | Dec 23, 2026 | Audit findings 10 to 30 (T271): meters show simulated output, Undo on resets, 44 px touch targets, two rows of pads in low windows, side by side layout under 900 px wide and 600 px high, neutral question buttons. |
| v6 | Dec 22, 2026 | Controls in reach: dimmer pinned, settings dock split into Level, Geometry, Zones, Color and Show tabs, position pad, Move tool on the preview (M). Safety rules unchanged from v5. |
| v5 | Dec 22, 2026 | Finish pass from Dave's audio-mixer screenshots ("Make it look like this"): near-black layered panels, text tabs with glowing underline, chunky keys, cue pads as channel cards with accent bars, glowing faders with metallic caps, master ring knob with RGB LED meters, LED checkboxes, glossy Blackout, alert banner and a bottom status bar. Layout, behavior and safety rules unchanged from v4. |
| v4 | Dec 21, 2026 | From Dave's screenshots: Live, Forge and Blind act as one segmented control, so pressing the current mode leaves Blind and staged edits ask Apply, Discard or Keep editing; a Live/Forge switch keeps Blind and says so. Questions are in-page dialogs, never `confirm()`. A late heartbeat is amber while Disarmed. Cube mode with no cube says why and what to do. The Blind strip never squeezes the Output filter. |
| v3 | Dec 18, 2026 | Gaffer dropped (Dave: "I dont want gaffer, get rid of that"). Describes the console as built: AV Stage Slate with Warm Paper light, DM Sans and IBM Plex Mono, 10 and 14 px corners. Places the Output filter, Show file and Session log in a settings dock under the rack tabs, and keeps a fifth header readout, Lock. Laser On stays magenta, apart from Blackout red. Blind is violet everywhere (no orchid). Arm, Laser On and pads are 56 px. Adds the in-order edit rule. |
| v2 | Dec 18, 2026 | Rebuilt on the AV by Dave design system (Gaffer dark theme, avbydave repo tokens): Archivo Expanded, Archivo and IBM Plex Mono; suite ground, surface and ink colors; Live green, Forge blue, Blind violet; suite spacing, 4 and 8 px corners, 32, 44 and 52 px controls; light Call Sheet theme through tokens. |
| v1 | Dec 18, 2026 | First draft: pro show-control look (grandMA3, Eos, Pangolin Beyond), four header readouts plus a diagnostics drawer, full-bleed stage, even cue grid in order, output bar never covered. Used its own palette and kept the teal, violet and orchid mode colors. |
