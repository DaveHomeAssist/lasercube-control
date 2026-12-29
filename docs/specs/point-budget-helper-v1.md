---
title: Point budget helper for Laser Live
version: 1
date: 2026-12-29
status: proposed, nothing built
source: written in the repo (Dave, project chat 2026-12-20 01:04 UTC, "with the other nine", item 8 of that list)
---

# Point budget helper for Laser Live v1

The cube draws 25,000 points a second. A picture with too many points is
redrawn too slowly and flickers. This tells you which clips will flicker before
you fire them, and fixes the ones it can with one button.

![Point budget helper](../../prototypes/show-tools-v1/point-budget.png)

[Open the drawing](../../prototypes/show-tools-v1/index.html#pts). It is not
connected to anything. The numbers in it are the measured ones in section 2.

## 1. What is there today

Checked on main `4840d97`, 2026-12-29, on the simulator.

| Piece | State |
|---|---|
| **Flicker** in the status bar under 20 redraws a second (T82, T83) | 🟢 Built. Only for the cue that is active now |
| Points meter against a budget (T49) | 🟡 Built, but it moved to Setup, Diagnostics with the new menus, away from the show |
| Warning when a file is imported | 🟡 Built for frames over 1,000 points |
| Points on each clip in the library | 🟡 A number, with no sign of whether it is too many |
| Anything that reduces the points | ⚪ None |

Four problems found while checking:

| # | Problem | Evidence |
|---|---|---|
| G1 | **SVG art is not held to its 500 points.** Every separate line costs a jump and its corners | 40 small triangles: 840 points. 80: 1,680 (14.9 a second). 200: 4,200 (6 a second) |
| G2 | The import warning assumes 25,000 points a second | At 12,000 a second a 900 point file imports with no warning. By calculation it redraws 13 times a second there |
| G3 | The warning on an SVG says "played as authored, not decimated", which is about ILDA files | Same three files |
| G4 | The limits do not agree: 600 for text, 833 on the meter, 1,000 at import, 1,250 for mirrors and the pill | Read in the code |

## 2. How much can be saved

A rough version of the simplifier in section 4 was run on frames taken from the
simulator, at the console's 25,000 points a second.

| Picture | Now | Simplified, gentle | Simplified, strong | Farthest the line moved |
|---|---|---|---|---|
| One circle, 2,400 points | 10.4 a second | 🟢 113.6 | 🟢 219.3 | 0.0002 |
| 8 wavy lines, 2,640 points | 9.5 | 🟢 39.6 | 🟢 71.0 | 0.0005 |
| 80 small triangles, 1,680 points | 14.9 | 🔴 10.4 | 🔴 15.6 | 0 |
| 200 small triangles, 4,200 points | 6.0 | 🔴 4.2 | 🔴 6.2 | 0 |

The field is 2 units wide. The test pictures were made for this and are not
show files.

**What that means:** files drawn with more points than they need are fixed with
no visible loss. Art made of many separate pieces is not, because the time goes
into jumps and corners. For that art the only real fixes are joining lines that
touch and leaving small ones out, and leaving out is the operator's choice.
Gentle can also be worse than doing nothing, so the helper keeps the best result
and never one with more points than the original.

## 3. What the operator sees

**One scale everywhere**, worked out from the scan rate in use:

| Level | Redraws a second | At 25,000 a second | Shown as |
|---|---|---|---|
| Steady | 30 or more | up to 833 points | nothing |
| Tight | 20 to 30 | 834 to 1,250 | amber diamond |
| Flickers | under 20 | over 1,250 | red square and "Flickers" |

| Place | Change |
|---|---|
| Clips and the media browser | The mark on each clip, for its worst frame, and a **Flickers** filter |
| Pad | The mark on a pad whose clip or effects will flicker, before it is fired |
| Status bar | The Flicker pill becomes a button. It opens the helper on the active clip |
| Import | "3 of 40 frames redraw 9.5 times a second and will flicker", with **Simplify** and **Keep as it is** |
| Clip menu | **Simplify…** and, once simplified, **Use the original** |

**The helper** shows the picture before and after, side by side and playing, with
points, redraws a second and lines left out for both. When the safe steps are
not enough it says so, and offers one more control:

> Best without losing anything: 15.6 a second. **Leave out small lines** ▭▭▭▬▭▭▭ 11 of 80 lines, 20 a second

The lines that would go are drawn in amber on the before picture. The number
comes from the actual result, not an estimate.

**When it is not the clip.** If a mirror or a low scan rate is the cause, the
helper says that: "Two mirrors make this 4 times the points", with **Open
effects**; or "The scan rate is 12,000", with **Open level**. It changes neither
by itself.

## 4. How it simplifies

Steps run in this order and stop as soon as the frame reaches the target. The
target is Steady, then 20 a second if Steady is out of reach.

| # | Step | Loses anything? |
|---|---|---|
| 1 | Remove repeated points beyond what a corner needs, and blank points beyond what a jump needs | No |
| 2 | Space the points of each line evenly, wider where there are more than needed. Ends and corners stay where they are | Less than 0.002 units |
| 3 | Join lines that touch end to end and have the same color | No |
| 4 | Draw lines in the order with the shortest jumps. Stills only: in a moving clip a new order for each frame would shimmer | No |
| 5 | Leave out the smallest lines, only as many as the operator chose | Yes, and it says how many |

Floors that no step goes past:

| Floor | Value | From |
|---|---|---|
| Widest step on a lit line | 0.03 units | T184 research. Inferred, not measured on the cube |
| Points held at a sharp corner | 1 | Half of the gentle setting in section 2 |
| Blank points before a line | 6 | What the SVG renderer uses today |

These floors live in one place, so T186 (the optimizer profile) and T187 (the
measurement on Nick's cube) can correct them once for everything.

A moving clip uses one spacing for all its frames, so brightness does not pump
from frame to frame. If one bad frame would coarsen the rest, the helper names it.

## 5. Rules

1. **The original stays.** The library keeps the source file and a `simplify`
   setting beside it. **Use the original** brings back the same frames, byte for
   byte.
2. Nothing is simplified without a click (PB1).
3. It runs on the clip in the library, never on live frames. The output path is
   not changed.
4. A pad that is playing the clip keeps playing it, and changes on its next fire,
   as every other clip change does (L29).
5. It never lights a blank point, never raises a color level and never draws
   outside the original line by more than step 2 allows. The output filter still
   runs on every frame.
6. Forge is not included. A burn path is drawn as it is, at its own speed.
7. In Blind the change is staged with the rest.

**Brightness on the wall.** Fewer blank points means more of each second is
spent lit, so a simplified clip can look brighter at the same dimmer. The levels
sent do not change. The helper shows the lit share before and after, and it needs
a look on the cube before anyone calls it verified.

## 6. Engine work

| # | Change |
|---|---|
| E1 | `src/budget.rs`: the scale in section 3, used by the pill, the meter, imports, text, motion and mirrors. Fixes G2, G3 and G4 |
| E2 | `src/simplify.rs`: section 4 as a pure function, frames in, frames and a report out |
| E3 | `MediaItem` gets an optional `simplify` setting. Frames are baked again from the source when it changes |
| E4 | `POST /api/media/simplify`: preview, apply, or use the original. The preview changes nothing |
| E5 | State adds each pad's worst redraw rate with its effects |

An older build ignores the setting and plays the original. It can drop the
setting when it writes the library, which only means pressing Simplify again.

## 7. Build order

| Step | What | Done when |
|---|---|---|
| 1 | E1, E5, the marks and the filter | You can see what will flicker. Useful alone |
| 2 | E2 to E4, steps 1 to 4 | Section 8, rows 1 to 7 in `cargo test` |
| 3 | The helper, the import offer, leaving out small lines | `node scripts/budget_acceptance.js` green in Chromium and WebKit |

## 8. Acceptance

| # | Check |
|---|---|
| 1 | The circle and wave files reach 20 a second or better, no point more than 0.002 from the original line |
| 2 | The 80 and 200 triangle files report that they cannot reach 20 without leaving lines out. The result never has more points than the original |
| 3 | No lit point where the original was blank, no color above the original, no lit step over 0.03 |
| 4 | Ends, corners and colors of every kept line are unchanged |
| 5 | Two runs give the same bytes. **Use the original** gives the first bytes back |
| 6 | A 5,000 frame clip finishes within 10 s off the output thread, and the engine tick stays in budget |
| 7 | At 12,000 points a second every level moves with it |
| 8 | Simplifying the clip on air changes nothing until the next fire |
| 9 | A pad with two mirrors is marked before it is fired, and the helper names the mirrors |
| 10 | Both themes, 1440, 1920 and phone, no page scroll, marks readable without color |

All on the simulator. Flicker and brightness need eyes on the cube.

## 9. Open for Dave

| # | Question | Recommended | If unanswered |
|---|---|---|---|
| PB1 | When an imported file will flicker, ask or fix it right away? | Ask, with Simplify as the first button. Laser files made by hand are tuned point by point, and today's promise is that they play as authored | It asks |
