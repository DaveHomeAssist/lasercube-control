---
title: Laser Live UI spec
version: 1
date: 2026-12-18
status: superseded by v2
source: Claude Doc https://claude.ai/artifact/RGVF5apPyBdizvfNhTu5KL, revision 1 (doc id c484e3bc-ad30-4274-8ec9-f863f74e72b7)
---

> **Superseded.** This is the first draft, kept for the record. The current
> version is [Laser Live UI spec v2](laser-live-ui-spec-v2.md). Text copied
> verbatim from revision 1 of the Claude Doc; only the formatting is Markdown.

# Laser Live UI spec v1

December 18, 2026. Scope: the Laser Live console (web UI served by the engine, also inside the native Mac and Windows shell). Visual and layout only. No change to safety behavior.

## Target

It should read like a piece of pro show-control software: grandMA3, ETC Eos, Pangolin Beyond, Resolume Arena. Those share a few traits: dark neutral chrome, one accent per state, dense but ordered information, big targets for the things you hit during a show, and small quiet text for everything else. Nothing decorative.

Acceptance test: an LD who has never seen it can tell within 3 seconds what mode it is in, whether output is live, and where Blackout is.

## What stays

- Two-step Arm then Laser On, Blackout on Space and Esc, Blind never arms.
- Mode identity: Live teal, Forge violet, Blind orchid. Armed amber frame, laser-on red frame.
- All existing controls and readouts keep working. Some move into a drawer.

## Layout

Fixed 4-zone grid, 1440 px minimum, scales to 1920 and 2560.

1. **Header, 48 px:** app mark, mode switch (Live, Forge, Blind) as one segmented control, output state pill (Disarmed, Armed, Laser on), source pill (Simulator or Cube), and on the right a Diagnostics button and the clock.
2. **Stage, left, flexible:** the preview canvas fills the zone edge to edge with 16 px padding. No floating boxes in the middle of the canvas.
3. **Rack, right, 400 px:** tabbed sections: Cues, Clips, Forge. One section visible at a time, scrolling inside its own pane only.
4. **Output bar, bottom of the rack, 144 px, always visible:** Arm, Laser On, Blackout. Never covered by scrolling content.

The second telemetry row is removed.

## Type

- **UI font:** Inter (or IBM Plex Sans), sentence case. No all-caps body text.
- **Numbers:** JetBrains Mono (or IBM Plex Mono), tabular figures, only for readouts, coordinates and timecode.
- **Scale:** 11 (meta), 13 (labels), 15 (body and buttons), 20 (section titles), 28 (state pill and Blackout).
- **Letter spacing:** 0 for text. Small caps with +0.06em only for the 11 px meta labels above readouts.
- **Weights:** 400 and 600 only.

## Color

- **Chrome:** neutral greys, no blue tint. bg #0B0C0E, panel #121418, raised #1A1D22, border #262A31, text #E6E8EB, muted #8A9099.
- **Accent:** only the current mode color, used for the active tab, the mode pill and focus rings. Not on every border.
- **State:** amber #F5A524 armed, red #FF3B30 laser on and Blackout, green #2FBF71 healthy. Each state color is used for that state only.
- **Contrast:** text at least 7:1 on panels. Readable at 2 m from a 24 inch screen in a dark room.

## Spacing and shape

- **Grid:** 4 px base. Spacing tokens 4, 8, 12, 16, 24, 32.
- **Radius:** 6 px on controls, 10 px on panels, 0 on the stage canvas.
- **Borders:** 1 px, border color only. No dashed borders except the Blind staging frame.
- **Buttons:** three sizes only. Small 28 px, regular 36 px, show 56 px (Arm, Laser On, cue pads, Blackout 72 px).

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
- Blind apply and discard live in a strip at the top of the output bar while Blind has staged edits: Apply to live (orchid) and Discard.

## States to design and screenshot

Live disarmed, Live armed, Live laser on, Forge, Blind with staged edit, Blind while laser on, Blackout, engine fault, USB unplugged, Diagnostics open. Each at 1440 and 1920 wide.

## Done means

- All states above captured on the simulator and reviewed side by side with the current screenshots.
- UI acceptance test, cargo test and clippy pass.
- No text under 11 px, no all-caps sentences, no element overlapping the stage center third.
- Blackout reachable with one click or key from every state.
