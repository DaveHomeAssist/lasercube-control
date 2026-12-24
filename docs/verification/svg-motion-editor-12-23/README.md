# SVG motion editor (T205), 12-23

Simulator only. No USB device was opened, `PAUSE.json` was not touched, and no
live output was checked. The packaged Mac and Windows apps were not tried by hand.

This lands [PR #13](https://github.com/DaveHomeAssist/lasercube-control/pull/13).
Its engine part was already on `main` in a newer form (T202 to T204), and the
console it was drawn for has been rebuilt since, so the editor is written again on
top of what `main` has. `main`'s engine was kept.

## What differs from spec v2, section 5.7

| Spec | Built | Why |
|---|---|---|
| Opened from New motion in the Clips tab | Add > Animate an SVG, Media menu, and Animate or Edit on a selected clip | The Clips tab got an Add menu (T257) |
| Shape list and track fields in the Clips tab | Beside the preview, in the editor | Panels can be moved, closed and popped out (T269) |
| `preview` for each frame | `play`: a run of up to 25 frames, before or after the output filter | One request per frame could not play smoothly |
| Bake replaces the item | A changed motion is a new item | Pads keep the clip they have |

## Checks

- `node scripts/motion_acceptance.js`: 55 checks. Opening, tracks, keys, leaving
  a shape out, the filtered preview, refusals, saving, a pad, the simulator, edit
  while on air, Blackout by Space and Esc from six places, unsaved changes, five
  window sizes, light and dark. CI runs it in Chromium and in WebKit.
- `scripts/pick_acceptance.js` now covers the editor's six lists.
- `motion_play_sends_the_frames_the_bake_makes` (`src/server.rs`): the preview
  frames are the frames a pad plays.
