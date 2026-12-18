---
title: Laser Live UI spec
version: 2
date: 2026-12-18
status: current
source: Claude Doc https://claude.ai/artifact/RGVF5apPyBdizvfNhTu5KL, revision 6 (doc id c484e3bc-ad30-4274-8ec9-f863f74e72b7)
---

> **Current version.** Copied verbatim from revision 6 of the Claude Doc;
> only the formatting is Markdown. The previous version is
> [Laser Live UI spec v1](laser-live-ui-spec-v1.md). A change to this spec is
> a new file (`laser-live-ui-spec-v3.md`) plus a change-log row, never an edit
> to this one.

# Laser Live UI spec v2

Version 2, December 18, 2026. Scope: the Laser Live console (web UI served by the engine, also inside the native Mac and Windows shell). Visual and layout only. No change to safety behavior.

## Target

Laser Live is an AV by Dave tool, so it uses the AV by Dave design system as it stands in the avbydave repo: the Gaffer dark theme in css/avd/tokens.css and design/av-workspace.tokens.json. No new palette, fonts or spacing. It should sit next to the Console Guide, Show Control and the rest of the suite and look like the same product, held to the standard of pro show-control software (grandMA3, ETC Eos, Pangolin Beyond): dense but ordered, big targets for show actions, quiet text for everything else.

Acceptance test: an LD who has never seen it can tell within 3 seconds what mode it is in, whether output is live, and where Blackout is.

## What stays

- Two-step Arm then Laser On, Blackout on Space and Esc, Blind never arms.
- A distinct look per mode, an armed frame and a laser-on frame, recolored to the suite’s tokens (see Color).
- All existing controls and readouts keep working. Some move into a drawer.

## Layout

Fixed 4-zone grid, 1440 px minimum, scales to 1920 and 2560.

1. **Header, 48 px:** app mark, mode switch (Live, Forge, Blind) as one segmented control, output state pill (Disarmed, Armed, Laser on), source pill (Simulator or Cube), and on the right a Diagnostics button and the clock.
2. **Stage, left, flexible:** the preview canvas fills the zone edge to edge with 16 px padding. No floating boxes in the middle of the canvas.
3. **Rack, right, 400 px:** tabbed sections: Cues, Clips, Forge. One section visible at a time, scrolling inside its own pane only.
4. **Output bar, bottom of the rack, 144 px, always visible:** Arm, Laser On, Blackout. Never covered by scrolling content.

The second telemetry row is removed.

## Type

- **Fonts:** the AV by Dave set, copied from css/avd/fonts. Archivo Expanded (--font-display) for the app name, section titles and the Blackout label. Archivo (--font-sans) for all labels and buttons, sentence case. IBM Plex Mono (--font-mono) only for readouts, coordinates and timecode, tabular figures.
- **Scale:** 11 (meta), 13 (labels), 15 (body and buttons), 20 (section titles), 28 (state pill and Blackout).
- **Letter spacing:** 0 for text. Wide tracking only on Archivo Expanded titles, as the suite already does.
- **No all-caps sentences.** Caps only on short meta labels above readouts.

## Color

- **Chrome:** Gaffer tokens only. --ground #0f0f0e, --surface #181816, --surface-raised #22221f, --surface-sunken #0a0a09 (stage canvas), --hairline #2f2f2b, --line-control #6e6c64, --ink #f2f0e9, --ink-muted #aba89e, --ink-faint #8f8c82.
- **Primary action:** --action (tape) #f2f0e9 with --on-action text, as across the suite.
- **States map to the suite’s state tokens:** Disarmed --state-idle, Armed --state-active #f4c21b, Laser on and Blackout --state-blocked #ff5b4e, healthy --state-done #45cc7a, warning --state-waiting #ff8b3d, Blind staged edits --state-automated #b58cff, Simulator --state-queued #5ba4ff.
- **Modes:** Live, Forge and Blind keep their own identity, but drawn from the same tokens: Live uses --state-done green, Forge --state-queued blue, Blind --state-automated violet with the striped staging frame. This replaces the current teal, violet and orchid, which aren’t in the suite.
- **Light theme:** support [data-theme="light"] (Call Sheet) for free by using only tokens, never raw hex in component CSS.

## Spacing and shape

- **Spacing:** suite tokens --space-1 to --space-7 (4, 8, 12, 16, 24, 32, 48).
- **Radius:** --radius-md 4px on controls, --radius-lg 8px on panels, --radius-0 on the stage canvas. Matches the suite’s squared-off look.
- **Borders:** 1 px --hairline, --line-control on inputs. No dashed borders except the Blind staging frame.
- **Controls:** suite sizes only. --control-sm 32px, --control-md 44px (default, also the touch minimum), --control-lg 52px for Arm, Laser On and cue pads. Blackout 72px.
- **Status dots:** --dot 10px, same as the suite.
- **Motion:** suite --fast 120ms and --ease curves, honoring reduced motion.

## Header telemetry

Keep 4 readouts in the header, each a meta label over a mono number: Output (pps), Frame rate, Watchdog (dot plus OK or Fault), Link (Sim, USB or None). Any readout that goes into warning turns amber, and fault turns red, in place.

Everything else moves into the Diagnostics drawer: points per frame, OSC port, zone and dwell, camera, cube output, peak RGB, lit points, cube buffer, samples per second, DAC rate, last USB error. The drawer slides over the stage from the right, 360 px wide, grouped as Engine, Output, USB and DAC, Inputs. A red dot on the Diagnostics button means a hidden readout is in fault.

## Stage

- Canvas fills the zone. Keep-in zone and horizon floor drawn as thin lines, not hatching.
- **Overlays pinned to corners only:** top left view name (Live view, Blind preview); top right wavelength legend and the Light and Keys toggles as one small button group; bottom left coordinates; bottom right status text.
- **Disarmed:** shows as a quiet watermark in the center at 40% opacity, not a boxed badge.
- **Blind:** the stage shows the staged edit with an orchid 2 px inset border. The live output picture-in-picture sits in the bottom right corner at 25% of stage width, labeled Live output, and never covers the center third.

## Rack: Cues

- Even 3-column grid, numbered in order 1 to 12, 56 px tall pads.
- Pad shows number top left (mono, muted) and name below (sans, 15 px). Active cue fills with the mode accent at 20% and a 2 px accent border.
- Empty slots show as dashed outlines with a plus, so the grid never has holes.
- Clip Player is not a cue pad. It moves to the Clips tab.

## Rack: Clips

Load files, file list, Play and Stop, rate slider with numeric field, loop toggle. Accepted formats line goes in muted 11 px text under the Load button.

## Rack: Forge

Unchanged controls, restyled to the tokens above. Blocked while Blind is on, with one line saying why.

## Output bar

- Arm and Laser On side by side, 56 px, outlined when available, filled amber or red when engaged, disabled at 40% opacity.
- Blackout full width below, 72 px, solid red, key hints Space and Esc in small keycaps inside.
- Blind apply and discard live in a strip at the top of the output bar while Blind has staged edits: Apply to live (Blind violet) and Discard.

## States to design and screenshot

Live disarmed, Live armed, Live laser on, Forge, Blind with staged edit, Blind while laser on, Blackout, engine fault, USB unplugged, Diagnostics open. Each at 1440 and 1920 wide.

## Done means

- All states above captured on the simulator and reviewed side by side with the current screenshots.
- UI acceptance test, cargo test and clippy pass.
- No text under 11 px, no all-caps sentences, no element overlapping the stage center third.
- Blackout reachable with one click or key from every state.

## Change log

Every revision bumps the version in the title and adds a row here, newest first.

| Version | Date | Change |
|---|---|---|
| v2 | Dec 18, 2026 | Rebuilt on the AV by Dave design system (Gaffer dark theme, avbydave repo tokens): Archivo Expanded, Archivo and IBM Plex Mono; suite ground, surface and ink colors; Live green, Forge blue, Blind violet; suite spacing, 4 and 8 px corners, 32, 44 and 52 px controls; light Call Sheet theme through tokens. |
| v1 | Dec 18, 2026 | First draft: pro show-control look (grandMA3, Eos, Pangolin Beyond), four header readouts plus a diagnostics drawer, full-bleed stage, even cue grid in order, output bar never covered. Used its own palette and kept the teal, violet and orchid mode colors. |
