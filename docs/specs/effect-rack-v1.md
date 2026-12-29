---
title: Effect rack for Laser Live
version: 1
date: 2026-12-29
status: built 2026-12-29 (T282), simulator only
source: written in the repo (Dave, project chat 2026-12-20 01:04 UTC, "with the other nine", item 7 of that list)
---

# Effect rack for Laser Live v1

A panel with real knobs for the effects the engine can already draw: Rotate,
Pulse, Wave, Mirror and Color cycle. Stack up to eight on a cue and turn the
knobs while it plays.

![Effect rack](../../prototypes/show-tools-v1/effect-rack.png)

[Open the drawing](../../prototypes/show-tools-v1/index.html#fx). The knobs
turn and the picture follows. It is not connected to anything.

## 1. What is there today

Checked on main `4840d97`, 2026-12-29.

| Piece | State |
|---|---|
| Five effects, up to 8 a cue, saved in the show (T131, `src/effects.rs`) | 🟢 Built |
| Set a cue's effects over HTTP, live or staged in Blind (`POST /api/cue_effects`) | 🟢 Built |
| "FX" on the pad name and a list in its tooltip | 🟢 Built |
| Any control on the screen to add, change or remove an effect | ⚪ None |

Four gaps in the engine show up as soon as a person turns a knob:

| # | Gap | Evidence |
|---|---|---|
| G1 | **Changing a speed makes the picture jump.** An effect's position is speed times the time since the engine started, so a new speed moves it at once | Measured on the simulator: LASER Text turning at 0.10 a second jumped 19 degrees for each 0.01 step, a few seconds after start. The jump grows with time: after an hour, 0.01 is 36 whole turns |
| G2 | An effect cannot be switched off and kept | No such field in `EffectLayer` |
| G3 | **A mirror can do nothing, in silence.** It is skipped when the picture would pass 1,250 points | Measured: a third mirror changed none of the built-in cues, and nothing said so |
| G4 | Effect edits use the plain session log entry, which only folds identical lines that follow each other | Read in the code: a drag mixed with other events, or one that gets a richer message, leaves a line for every step |

## 2. The panel

**Effects** is a twelfth movable panel. It opens as a tab beside Cues and
Clips, and it docks, splits, pops out and saves in layouts like the rest.

| Part | What it does |
|---|---|
| Title | The cue being edited: number and name |
| **Follow live** | On by default: the rack shows the cue that is active. **Edit effects…** on a pad's menu pins the rack to that pad without firing it |
| Readout | Points and redraws a second with these effects, for the active cue |
| Effect units | One per effect, drawn in order from top to bottom |
| **Add effect** | A menu of the five, each with its default settings. Disabled at eight |
| **Clear** | Removes all. The button becomes **Undo** until the next change, as the reset buttons do today |

### Each unit

| Effect | Controls | Range (engine limits) | Default |
|---|---|---|---|
| Rotate | Speed, turns a second. Negative turns clockwise | -10 to 10 | 0.25 |
| Pulse (`scale`) | Smallest, Largest, Speed | 25% to 125%, -10 to 10 | 60%, 100%, 0.5 |
| Wave | Height, Waves across, Speed | 0 to 25%, 0 to 8, -10 to 10 | 5%, 2, 0.5 |
| Mirror | Left and right, Top and bottom, Both | Three choices | Left and right |
| Color cycle | Speed | -10 to 10 | 0.5 |

- **On / Off** keeps the settings.
- **Order** changes by dragging the grip or with the arrow buttons. Order
  matters: Rotate then Mirror folds a turning shape; Mirror then Rotate turns
  the folded shape.
- Speed knobs give most of their travel to -2 to 2, where shows live. Typing
  reaches the full range.
- "Pulse" is not called Size, because the Geometry panel already has a Size
  control for the whole picture.

### Knobs

The console's rule is that a plain ring only reads. These have a metal cap and
a pointer, so they look like something you turn.

| Input | Result |
|---|---|
| Drag up or down | Turns it. Shift for fine steps |
| Arrow keys, Page Up, Page Down | Small and large steps |
| Double click | Back to the default |
| Click the number | Type a value |
| Mouse wheel | Nothing. The wheel scrolls the panel (T274) |
| Space, Esc | Blackout, also in the middle of a drag |

Knobs are 44 px with a touch screen and are sliders to a screen reader.

## 3. Rules

1. **Nothing here turns light on.** Effects do not arm, light, fire a cue or
   change the dimmer, zones or masks. Every frame still goes through the output
   filter after its effects.
2. No effect raises brightness. That is tested today and stays tested.
3. Edits to the active cue show at once. Edits to another pad show when it
   fires.
4. In Blind, edits are staged and shown in the Blind preview, and go live with
   Apply.
5. Show mode only. In Forge the panel says "Effects are for Live" and changes
   nothing.
6. Edits go to the engine one at a time, in order (L25), at most about 30 a
   second, and the last position always arrives.
7. Shows without effects load, play and save byte for byte as today.

## 4. Engine work

| # | Change | Detail |
|---|---|---|
| E1 | Speed changes without a jump (G1) | Each layer gets a runtime phase. On a speed change at time `t`, `phase += (old speed - new speed) * t`, and the position is `speed * t + phase`. Not saved in the show. An outgoing look keeps its phase through a crossfade |
| E2 | Tell layers apart | An optional `key` on each layer, sent by the page and returned by the engine, so moving or removing a unit does not restart its neighbors. Without a key, same place and same kind counts as the same layer |
| E3 | `on` for each layer (G2) | Optional, true when left out, and left out of the file when true |
| E4 | Say when a mirror is skipped (G3) | State adds the skipped layer and why. The unit reads "Not drawn: this would pass 1,250 points" in amber |
| E5 | One log line per drag (G4) | Use the log's existing keyed entry, as the sliders do |

**Older builds:** a show with a unit switched off opens in an older build with
that unit on, because the older build does not know the field. Test and
document it.

## 5. Build order

| Step | What | Done when |
|---|---|---|
| 1 | E1 to E5 | `cargo test` covers section 6, rows 1 to 6 |
| 2 | The panel, knobs, pad menu item, twelfth panel in `panels.js` and the desktop app's `policy.rs` | `node scripts/effects_acceptance.js` green in Chromium and WebKit |
| 3 | A page in the operator guide and new pictures | Read by Dave |

## 6. Acceptance

| # | Check |
|---|---|
| 1 | Sweep a speed knob from -10 to 10 with the engine clock at 5 s and at 10 h: no lit point moves further between two frames than the faster speed alone explains |
| 2 | Removing or moving one unit leaves the others where they were |
| 3 | A unit that is off gives the same frame as a cue without it |
| 4 | A skipped mirror is reported, and clears when there is room |
| 5 | No effect route can arm or light, change the dimmer or change the active cue |
| 6 | A show without effects saves byte for byte as before; one with all five and an off unit comes back the same |
| 7 | One knob drag sends in order, ends on the released value and leaves one log line |
| 8 | Space and Esc black out during a drag, from the panel's own window too |
| 9 | Follow live tracks a cue fired by OSC. A pinned pad stays put |
| 10 | Blind: the live output is unchanged until Apply |
| 11 | Both themes at 1440, 1920 and phone, no page scroll, keyboard only |

All on the simulator. How a wave or a fast spin looks on the cube's mirrors
needs a session with Nick.

## 7. Left out

- Setting the live picture to a fixed angle. That is the rotate control being
  built separately on 12-29, and it works on the whole output, not one cue.
- Effect speeds locked to tap tempo, and MIDI or OSC control of the knobs. The
  `key` in E2 leaves a place for both.
- New kinds of effect, and effects on the whole show.

## 8. As built, 2026-12-29

Dave approved the build on 12-29. Section 1 describes the app before it.

| Point | As built |
|---|---|
| Panel code | `src/ui/effects.js`, `src/ui/effects.css` |
| Late edits | Each edit says if it was made in Blind. The engine refuses one that arrives after Blind went on or off |
| A cue change in a drag | The knob keeps its own cue until it is let go, then the rack follows |
| Home and End on a knob | Go to the ends of its range, as sliders do |
| Pulse | Smallest and Largest stop at each other |
| "Not drawn" and the readout | For the live cue only. In Blind, or on another pad, the rack says so instead |
| Not checked | The cube's mirrors, and the packaged Mac and Windows apps by hand |
