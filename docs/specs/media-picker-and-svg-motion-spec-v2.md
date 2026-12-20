---
title: Media Picker and SVG Motion Converter spec
version: 2
date: 2026-12-20
status: current
source: written in the repo (project thread "Spec Media Picker and SVG motion converter"); v2 records Dave's M1 to M4 decisions
---

> **Current version.** The previous version is
> [spec v1](media-picker-and-svg-motion-spec-v1.md) (superseded). A change to this spec is a new file
> (`media-picker-and-svg-motion-spec-v3.md`) plus a change-log row, never an
> edit to this one. Spec and docs only: no feature code ships with this file.
> The build is queued as TASKS.md rows T196 to T209.

# Media Picker and SVG Motion Converter spec v2

Two Show Mode features that build on the existing Clip Player:

1. **Media Picker:** a library of `.ild` and `.svg` clips and sequences that
   lives across sessions, with a browser in the Clips tab for choosing what a
   cue pad plays.
2. **SVG Motion Converter:** turns a static SVG plus a motion recipe, or an
   SVG that already carries SMIL animation, into an animated laser frame
   sequence (keyframes, transforms, path draw-on, trace, fades), tuned for
   25 kpps, saved into the same library.

Both produce one thing: a **media item**, an ordered list of frames that plays
through the existing clip path. Neither adds an output path.

## 1. What exists today (main at 7e309cb)

| Area | File | What it does today | Status |
|---|---|---|---|
| Clip Player | `src/clip.rs` | `load_clip()` turns uploaded base64 `.ild` / `.svg` files into one `Clip` (frames + fps + warnings). Numbered sequences sort by the last number in the name. SVG frames render at `SVG_FRAME_POINTS` = 500 with nearest-neighbour order (T81) and corner dwell (T88). Caps: `MAX_CLIP_FRAMES` 5,000, `MAX_FRAME_POINTS` 8,000 | 🟢 |
| ILDA import | `src/ilda.rs` | Formats 0/1/2/4/5, Format 2 palettes, 64-colour default, `ParseLimits` pre-pass, big-frame warning over `BIG_FRAME_POINTS` 1,000 (T182) | 🟢 |
| SVG import | `src/svg_path.rs` | `parse_svg_polylines()`: `<line>`, `<rect>`, `<polyline>`, `<polygon>`, `<path>` with M/L/H/V/Z only, `stroke="#rrggbb"` only, normalized per file to its own bounds | 🟨 partial |
| Engine clip slot | `src/server.rs` `AppStateInner.clip` | One global `Option<Arc<Clip>>`, played only when the active pad's pattern is `PatternKind::Clip` | 🟨 one slot |
| Render order | `src/server.rs` `Src::Clip` | `clip.frame_at(elapsed)` → `apply_effects()` (T131) → crossfade (T125) → `SafetyFilter::apply()` | 🟢 |
| Cue pads | `src/cues.rs` | `CuePad { id, label, pattern, color, effects }`; 11 built-in pads, pad 10 is the Clip Player | 🟢 |
| Show files | `src/showfile.rs` | `.lcc` JSON v1, 256 KiB cap, cues + safety config; "A clip loaded into the Clip Player cue is not part of the file" | 🟨 no media |
| Clips tab UI | `src/ui/index.html` `#panelClips` | Load files, list, Play, Stop, clip rate, a Loop checkbox | 🟢 |
| UI layout | `docs/specs/laser-live-ui-spec-v3.md` | Header, Stage, 400 px Rack (Cues, Clips, Forge tabs + settings dock), 144 px Output bar; Stage Slate dark + Warm Paper light | 🟢 |

### Gaps found while reading the code

These are real defects or limits in the current import path. The motion
converter cannot be built correctly on top of them, so they are the first rows.

| # | Gap | Where | Effect | Fix row |
|---|---|---|---|---|
| G1 | Each SVG in a numbered sequence is normalized to its **own** bounds; `viewBox` is ignored | `clip.rs` `load_clip()` calls `parse_svg_polylines(&text, 0.5)` per file | An SVG sequence whose drawing moves or grows "breathes": every frame is rescaled to fill the same box, so motion authored in the frames is partly erased | T196 |
| G2 | Path curves are dropped silently: `C/S/Q/T/A` fall into the `_ => idx += 1` arm, so their numbers are skipped and the current point is not moved | `svg_path.rs` `parse_path_d()` | Most exported SVGs (Illustrator, Inkscape, Figma) are mostly curves: they import as broken straight-line fragments with no warning | T197 |
| G3 | The tokenizer splits on letters, so `1e-3` becomes `1`, command `e`, `-3`; compact numbers like `10-5` parse as one bad token (read as 0.0) | `svg_path.rs` `parse_path_d()` | Coordinates jump to 0,0 on common minified paths | T197 |
| G4 | No `<g>`, no `transform`, no `<circle>` / `<ellipse>`, no `style="stroke:..."`, no named or 3-digit colours, no inheritance | `svg_path.rs` | Grouped or transformed art lands in the wrong place; circles vanish | T197 |
| G5 | The Loop checkbox is `checked disabled` and not read anywhere; `Clip::frame_index()` always loops | `index.html` `#clipLoop`, `clip.rs` | Play once / hold last frame is not possible; the control looks like a setting but is not one | T200 |
| G6 | One clip slot for the whole engine, not saved in show files | `server.rs`, `showfile.rs` | A show cannot have more than one clip cue; reopening a show loses the clip | T198, T199 |

## 2. Goals and non-goals

| Goal | Status in v1 |
|---|---|
| Any cue pad can play any library item (ILD, SVG still, SVG sequence, motion) | In scope |
| Library persists across restarts and is referenced (not embedded) by show files | In scope |
| Picker browses, searches, previews and assigns, inside the Clips tab, no page scroll | In scope |
| Converter bakes SMIL-animated SVGs (subset in section 5.3) | In scope |
| Converter bakes static SVG + operator recipe (draw-on, draw-off, trace, transform keyframes, fade, stagger) | In scope |
| Every frame goes effects → crossfade → SafetyFilter | Invariant |
| Fills: drawn as outlines only, with a warning | In scope (no hatch, no raster in v1) |
| Raster images, `<image>`, hatch fill, `<text>` layout, CSS `@keyframes`, Lottie, video | ⚫ Out of v1 (see section 9) |
| New OSC addresses | ⚫ Out of v1: pads are already addressable by `/lasercube/cue/<n>` |

## 3. Architecture

```
            ┌──────────── import ────────────┐
 .ild ──┐   │                                │
 .svg ──┼──►│  media::import()               │──► MediaItem (frames, fps, playback, warnings)
 seq  ──┘   │   ilda::parse_ilda             │        │      stored in MediaLibrary (disk)
            │   svg_doc::parse  (T197)       │        │
 .svg ─────►│  motion::bake(doc, recipe) ────┘        │
 (+recipe)  └────────────────────────────────┘        ▼
                                              CuePad.media = Some(MediaRef)
                                                       │  fire pad
                                                       ▼
            frame_at(t) ──► apply_effects ──► crossfade ──► SafetyFilter::apply ──► DAC / sim
                            (T131, per pad)   (T125)       (zones, masks, dwell, hot-spot, dimmer cap)
```

Rules the boundaries keep:

- **One frame contract.** A media item is `Vec<Vec<LaserPoint>>` + fps +
  playback mode, exactly what `Clip` is today. The engine plays it through
  `Src::Clip`. `Clip` becomes the in-memory form of a `MediaItem`; nothing
  downstream of `frame_at()` changes.
- **Source is the truth, frames are a cache.** The library stores each item's
  original bytes (and, for motion items, the recipe). Baked frames are a cache
  that can be rebuilt from source. A later parser fix (G2) or a recipe edit
  re-bakes without the operator re-importing anything.
- **Bake, not live evaluation, in v1.** Motion is evaluated once at import into
  frames. Live per-frame evaluation (needed for tempo-synced or OSC-driven
  motion parameters) can come later behind the same `MediaItem` contract,
  because the recipe is kept. See decision M2.
- **Converter and picker never touch output state.** They do not arm, do not
  change the dimmer, the safety config, the scan rate or the hardware lock.
  Nothing they do can raise brightness above what the SafetyFilter allows.

### 3.1 New modules

| Module | Owns | Depends on |
|---|---|---|
| `src/svg_doc.rs` (T197) | SVG document model: element tree with ids, `<g>`, `transform`, `viewBox`, shapes, full path grammar, adaptive curve flattening, stroke colour and opacity with inheritance, fill-only shapes as outlines | XML reader (decision M1) |
| `src/media.rs` (T198) | `MediaItem`, `MediaRef`, `MediaLibrary` (index + store on disk), import of `.ild` / `.svg` / sequences, preview thumbnails | `clip.rs`, `ilda.rs`, `svg_doc.rs` |
| `src/motion.rs` (T202 to T204) | `MotionRecipe`, SMIL timing model, `bake()` | `svg_doc.rs`, `clip::svg_show_frame` |

`svg_path.rs` keeps its Burn planner functions (`resample_constant_velocity`,
`build_framing_preview`, `hatch_fill`, `burn_paths`); `parse_svg_polylines()`
becomes a thin wrapper over `svg_doc` so Burn import gets the same parser fixes.
Burn output stays byte-identical for files the old parser read correctly
(golden test in T197).

## 4. Media Picker

### 4.1 Data model

```rust
/// Stable id: first 12 hex chars of SHA-256 over the source bytes (sorted
/// file names + bytes for a sequence; source + canonical recipe JSON for motion).
pub struct MediaId(String);

pub enum MediaKind { Ild, IldSeq, Svg, SvgSeq, Motion }

pub enum Playback { Loop, Once, OnceHold, PingPong }   // G5

pub struct MediaItem {
    pub id: MediaId,
    pub name: String,            // operator label, editable, max 40 chars
    pub kind: MediaKind,
    pub files: Vec<String>,      // source file names, in play order
    pub fps: f32,                // sanitize_fps: 1..=60
    pub playback: Playback,
    pub frames: usize,
    pub max_points: usize,
    pub warnings: Vec<String>,   // same strings Clip carries today
    pub created_utc: String,
}

/// What a cue pad and a show file hold. The name lets a show say which
/// item is missing on a machine that does not have it.
pub struct MediaRef { pub id: MediaId, pub name: String }
```

- `CuePad` gains `media: Option<MediaRef>` with `#[serde(default, skip_serializing_if = "Option::is_none")]`, the same pattern T131 used for `effects`, so `.lcc` v1 files from before this load unchanged and the show format stays version 1.
- A pad with `media: Some(..)` plays it; its `pattern` is set to a new `PatternKind::Media` (generates one blanked point, like `Clip`). Pad 10 "Clip Player" stays as the ad-hoc slot: loading files in the Clips tab the old way imports them into the library and points pad 10 at the result, so today's workflow and the T52 soak keep working.
- The engine holds a bounded cache `HashMap<MediaId, Arc<Clip>>` of decoded items for pads in the current show (at most 64 pads, `MAX_CUES`). The one-slot `inner.clip` is replaced by "the active pad's media item".
- `Clip::frame_index()` takes the playback mode. `Once` blanks after the last frame, `OnceHold` holds it (the Show dwell guard still blanks a held frame that stalls on one spot), `PingPong` runs forward then back.

### 4.2 Library on disk

```
<media dir>/
  index.json                   { "format": "lasercube-media", "version": 1, "items": [MediaItem...] }
  <id>/source/<file>           original bytes, as uploaded
  <id>/recipe.json             motion items only
  <id>/frames.bin              baked cache (LaserPoint frames, little-endian, versioned header)
```

- `--media-dir PATH` (and `LASERCUBE_MEDIA_DIR`), default `$HOME/.lasercube-control/media` on macOS and Linux, `%APPDATA%\lasercube-control\media` on Windows, read from the environment without a new crate. Never a hardcoded user path.
- `index.json` is written to a temp file and renamed, so a crash mid-write leaves the last good index. An index that does not parse is moved aside to `index.bad-<utc>.json` and an empty library starts; the event log says so.
- Limits: 512 items, 64 MiB of source in total, the existing 8 MiB request body. Over a limit, import is refused with a message naming the limit.
- A missing or stale `frames.bin` is rebuilt from source on first use. The cache header carries the parser version, so a parser fix re-bakes once.

### 4.3 API

All `POST` routes go through `check_request()` (Host, Origin, JSON content type), as every route does today.

| Route | Body / query | Result |
|---|---|---|
| `GET /api/media` | `?q=&kind=` | `{ items: [MediaItem], dir, used_bytes, limit_bytes }` |
| `POST /api/media` | `{ "action": "import", "files": [ClipFile], "name"?, "fps"?, "playback"? }` | the new `MediaItem` (or the existing one when the id already exists: import is idempotent) |
| `POST /api/media` | `{ "action": "rename" \| "set_playback" \| "set_fps", "id", ... }` | updated item |
| `POST /api/media` | `{ "action": "delete", "id" }` | refused with the pad list while any pad in the current show uses it |
| `GET /api/media/preview` | `?id=&frame=&max=200` | source points of one frame, down-sampled to `max`, **pre-filter**, labeled as source |
| `POST /api/cue_media` | `{ "cue": n, "media": id \| null }` | mirrors `/api/cue_effects`; assigning sets `pattern = Media`, clearing restores `Blank` |

`/api/clip` keeps working (load, play, rate, clear) and becomes a wrapper: `load` imports into the library and assigns pad 10.

### 4.4 Assignment while live (decision M4)

Assigning media to a pad never changes what is on output until that pad is
fired. If the pad is the one playing, the pad shows a **Pending** badge and the
new item starts on the next fire. In Blind, assignment is a staged edit like
any other and lands with Apply to live. Reason: a library click must not be a
cue change, and the operator decides when new content reaches the air.

The Pending badge (decided with M4, L29):

| Case | Badge |
|---|---|
| Media assigned to the playing pad | Amber `Next fire: <item name>` on the pad, full name in the tooltip |
| Pad cleared while playing | `Next fire: blank` |
| Reassigned again before firing | Shows the newest assignment only |
| Reassigned back to the item that is playing | Badge clears |
| Pad fired | Badge clears; the new item plays |
| Pad not playing | No badge: the assignment is simply the pad's content |

The same text appears in the picker's Selected panel while that item is
pending on a pad.

### 4.5 Show files

- `.lcc` saves each pad's `MediaRef` (id + name), not the media bytes. The 256 KiB cap stays.
- Loading a show whose pad references an id the library does not have: the show still loads (blackout and DISARMED, as today), the pad shows **Missing: <name>** in amber and plays blank, and the load result lists the missing names. Nothing else in the show is refused for it.
- A portable bundle (`.lccz` with the media inside) is left for later (section 9).

### 4.6 Picker UI (Clips tab)

Follows UI spec v3: rack 400 px, the tab scrolls inside its own pane, settings
dock and Output bar stay visible, page never scrolls (`100dvh`), every colour
from `--av-*` tokens so the Light / Dark toggle covers it with no extra CSS.

```
┌ Clips ─────────────────────────────────────┐
│ [ Search media…            ] [Import] [New motion]
│ (All) (ILD) (SVG) (Seq) (Motion)  · 23 items, 4.1 / 64 MiB
│ ┌──────┬─────────────────────────────────┐ │  ← list scrolls inside its panel
│ │ ▢thumb│ Logo spin        Motion  ⚠1     │ │
│ │      │ 250 fr · 25 fps · 480 pts · Loop │ │
│ ├──────┼─────────────────────────────────┤ │
│ │ ▢thumb│ tunnel_###.svg   Seq           │ │
│ └──────┴─────────────────────────────────┘ │
│ ┌ Selected ──────────────────────────────┐ │
│ │ [ source preview canvas, 360×200 ]     │ │
│ │ Playback (Loop|Once|Hold|Ping-pong)  Rate [25]
│ │ Warnings (1) ▸                          │ │
│ │ [Assign to pad…] [Edit motion] [Rename] [Delete]
│ └────────────────────────────────────────┘ │
└────────────────────────────────────────────┘
```

| Element | Behaviour |
|---|---|
| Search | Filters by name and file names as you type, client side |
| Kind chips | One selected at a time, `All` default |
| Row | 56 px; 48×48 vector thumbnail on a canvas (first frame from `/api/media/preview`, stage-well colours in both themes); name 15 px; mono meta line 11 px; warning count badge amber |
| Selected preview | Animates the item's source frames at its fps, clearly labeled "Source preview (before output filter)" so it is never mistaken for live output |
| Assign to pad… | Enters assign mode: the Cues tab opens, pads get a violet-free outline in `--av-info`, clicking a pad assigns, a **Cancel** button ends it. Empty dashed pads (UI spec v3) open the picker with that pad as the target |
| Drag and drop | Dragging a row onto a pad in the Cues tab assigns (optional; buttons are the primary path) |
| Delete | Confirms inline (no browser dialog); refused with the pad list while in use |
| Import | Same hidden file input as today (`.ild,.svg`, multiple); several files with a shared stem import as one sequence |
| Empty library | One line: "No media yet. Import .ild or .svg files, or make a motion clip." |

**Keys.** Space and Esc stay Blackout everywhere, including inside the picker
and the motion editor. No picker or editor action uses Space or Esc. Arrow
keys move the selection, Enter opens Assign, focus never traps.

## 5. SVG Motion Converter

### 5.1 What it makes

A motion item is a `MediaItem` with `kind: Motion`, fps 1 to 60 (default 25),
a duration, a playback mode, and baked frames. It plays on any pad like any
other item and carries effect layers like any other pad. It is authored
motion inside the artwork; T131 effect layers stay the tool for whole-frame
periodic motion (spin, breathe, mirror, wave, colour cycle). The converter
warns when a recipe is only a whole-frame rotate or scale and suggests the
effect layer instead.

### 5.2 Inputs

| Input | Detected by | Result |
|---|---|---|
| Static SVG + recipe | No SMIL elements, or the operator ignores them | Recipe drives motion |
| SVG with SMIL animation | `<animate>`, `<animateTransform>`, `<animateMotion>`, `<set>` present | Authored timing drives motion; a recipe can add to it (draw-on on top of authored movement) |
| Numbered SVG sequence | Several files | Not a converter input: imports as `SvgSeq` (with the G1 fix) |

### 5.3 SMIL subset (v1)

| Feature | Supported values |
|---|---|
| Elements | `animate`, `animateTransform`, `animateMotion` (with `path` or `mpath`, `rotate="auto"`, `auto-reverse`), `set` |
| Target | Parent element, or `href` / `xlink:href="#id"` |
| Attributes animated | Geometry: `x y width height cx cy r rx ry x1 y1 x2 y2 points d` (`d` and `points` only when every value has the same command structure, else the animation is ignored with a warning). Paint: `stroke`, `stroke-opacity`, `opacity`. Reveal: `stroke-dashoffset`, `stroke-dasharray`. Visibility: `display`, `visibility` |
| `animateTransform` | `translate`, `scale`, `rotate` (with centre), `skewX`, `skewY`; `additive="sum"` and `replace` |
| Timing | `begin` as a clock value or offset list (`0s`, `1.5s`, `0s;3s`); `dur`; `end`; `repeatCount` (number or `indefinite`); `repeatDur`; `fill="freeze"` or `remove` |
| Interpolation | `values`, `from`, `to`, `by`, `keyTimes`, `calcMode` `linear`, `discrete`, `paced`, `spline` with `keySplines` |
| Not supported (warning, then ignored) | Event and syncbase begins (`click`, `a.end`), `accumulate="sum"`, `animateColor`, CSS `@keyframes`, scripts |

Duration of the bake: the longest finite animation end, or one full cycle of
the least common period for `indefinite` repeats, capped at 60 s; the operator
can override it.

### 5.4 Recipe (static SVG)

The recipe is JSON, stored as `recipe.json`, versioned, and is what the editor
edits. Targets are element ids, group ids, or `*` (every drawable path).

```json
{
  "format": "lasercube-motion", "version": 1,
  "duration_s": 6.0, "fps": 25, "playback": "loop",
  "points_per_frame": 500,
  "tracks": [
    { "target": "*", "kind": "draw_on", "from_s": 0.0, "to_s": 2.0,
      "easing": "ease_out", "stagger_s": 0.08, "order": "document" },
    { "target": "#logo", "kind": "transform", "pivot": [0.0, 0.0],
      "keys": [ { "t": 2.0, "scale": 1.0, "rotate_deg": 0 },
                { "t": 4.0, "scale": 1.15, "rotate_deg": 15, "easing": "ease_in_out" } ] },
    { "target": "*", "kind": "trace", "from_s": 4.0, "to_s": 5.5, "window": 0.2 },
    { "target": "*", "kind": "draw_off", "from_s": 5.5, "to_s": 6.0 }
  ]
}
```

| Track kind | What it does | Notes |
|---|---|---|
| `draw_on` / `draw_off` | Reveals or hides each path by arc length from 0 to 1 | `order`: `document`, `nearest` (T81 order), `reverse`; `stagger_s` offsets each path |
| `trace` | A lit window of length `window` (0..1 of path length) travels along each path | The "comet" look |
| `transform` | Keyframed `translate [x,y]`, `scale`, `scale_xy`, `rotate_deg`, `skew_deg` around `pivot` (normalized units) | Composes after the element's own SVG transform |
| `fade` | Keyframed `opacity` 0..1 per target | Multiplies colour; cannot exceed the source colour |
| `color` | Keyframed `stroke` per target | Authored colour, like an ILDA palette colour; the dimmer cap and colour balance still apply after |
| `visible` | Discrete on/off windows | For cuts |

Easing: `linear`, `ease_in`, `ease_out`, `ease_in_out`, `step`,
`cubic_bezier [x1,y1,x2,y2]` (the same maths as SMIL `keySplines`).

### 5.5 Baking for 25 kpps

`motion::bake(doc, recipe) -> Result<Baked, String>` is a pure function: same
inputs, byte-identical frames (golden-hash test). For each frame time
`t = i / fps`:

1. **Evaluate** every animation and track at `t`: transforms, geometry, paint, reveal windows.
2. **Flatten** curves with the T197 adaptive flattener at a fixed tolerance in normalized units (default 0.002), after transforms, so scaled-up art stays smooth.
3. **Normalize with one mapping for the whole bake** (the G1 lesson): `viewBox` if present, else the union of bounds over every sampled frame, into ±0.5 like today's `parse_svg_polylines(.., 0.5)`. Motion is never rescaled away.
4. **Clip reveal windows** (`draw_on`, `trace`, dash arrays) by arc length.
5. **Render** with `svg_show_frame()` (T81 order, T88 corner dwell, 6-point blanked jumps), with two changes behind a `ShowFrameOptions` struct so today's clip output stays byte-identical:
   - **Constant spacing, not constant count.** Lit point spacing is fixed from the full, fully drawn artwork at `points_per_frame`. A half-drawn frame has about half the lit points. With constant count, a short partial path would get all 500 points and read several times brighter than the full drawing.
   - **Locked path order.** The drawing order is computed once from the full artwork and kept for every frame, so blanked jumps do not reshuffle between frames (visible as flicker on the jump paths).
6. **Check** each frame: lit points over `MAX_FRAME_POINTS` 8,000 refuses the bake; over `BIG_FRAME_POINTS` 1,000 or under `FLICKER_WARN_HZ` 20 Hz at the current scan rate warns with the frame range.
7. **Dry run through a SafetyFilter.** The bake result is run once through a SafetyFilter built from the current safety config in simulator mode, and frames where the dwell guard, hot-spot guard or keep-out would blank most lit points are listed as warnings ("frames 1 to 6: draw-on head is a near-static spot, the dwell guard will blank it"). This is advisory: the live SafetyFilter still runs on every frame at play time, whatever the dry run said.

Limits, all refused with a message: bake duration 60 s, 1,500 frames per motion
item (inside `MAX_CLIP_FRAMES`), 2,000 elements, 200,000 flattened points per
frame before resampling, 10 s of bake CPU time (checked between frames).

Fill handling: shapes with `fill` and no stroke are drawn as their outline in
the fill colour, with one warning per file ("fills drawn as outlines; hatch and
raster fill are not in v1"). `<image>`, `<text>`, `<foreignObject>`,
`<pattern>`, masks, clip paths and filters are skipped with a warning naming
the element count. Gradients use their first stop colour, with a warning.

### 5.6 Converter API

| Route | Body | Result |
|---|---|---|
| `POST /api/motion` | `{ "action": "inspect", "file": ClipFile }` | element tree (id, tag, path length, has-animation), detected SMIL animations, document duration, warnings |
| `POST /api/motion` | `{ "action": "preview", "file", "recipe", "t": 1.25, "filtered": false }` | one frame's points. `filtered: true` runs it through a SafetyFilter copy of the current config (simulator only, never sent to the DAC), like the live view's build path in `build_state_response()` |
| `POST /api/motion` | `{ "action": "bake", "file", "recipe", "name" }` | the new `MediaItem` in the library, with warnings |
| `POST /api/motion` | `{ "action": "rebake", "id", "recipe" }` | a new item (new id, since the recipe changed); pads keep the old id until reassigned |

### 5.7 Motion editor UI

Opened from **New motion** or **Edit motion** in the Clips tab.

- **Stage zone becomes the editor canvas** while the editor is open, the same way Blind takes the stage: a dashed `--av-info` 2 px inset frame, title "Motion editor" top left. The **live output picture-in-picture** sits bottom right at 25% of stage width, labeled Live output, never covering the centre third (UI spec v3, Blind). Output bar and Blackout stay visible and work.
- **Timeline strip** across the bottom of the stage zone, fixed 160 px: ruler in seconds, one row per track, keyframe diamonds, a playhead, Play / Pause button, a loop toggle. The rows list scrolls inside the strip; the page does not scroll.
- **Rack (Clips tab) shows the element list and the selected track's fields**: element tree with checkboxes (include / exclude), track list, add track (Draw on, Draw off, Trace, Transform, Fade, Colour, Visible), easing picker, numeric fields with the `orderedPoster` pattern (edits in order, newest replaces queued).
- **Preview toggle:** Source / Through output filter. Default Source. Scrubbing calls `preview` with a 30 ms debounce.
- **Readouts** (mono): frames, duration, max points, estimated frame rate at the current scan rate, warnings count. Warnings in amber, refusals in red, in place.
- **Bake** saves to the library and returns to the picker with the new item selected. **Close** without baking asks inline if there are unsaved changes.
- **Keys:** Space and Esc remain Blackout. Play / Pause is the **P** key and the button. `[` and `]` step one frame. No editor key arms or fires cues.
- Light / Dark: tokens only; the canvas uses the stage-well colours, the beam colours are the artwork's own.

## 6. Safety invariants (acceptance)

| # | Invariant | Test |
|---|---|---|
| S1 | Every media and motion frame reaches the DAC only through `apply_effects` → crossfade → `SafetyFilter::apply` | Integration test on the mock cube (T188 harness): a pad with a motion item, check the bytes match a filter applied by hand |
| S2 | Picker and converter never arm, never change dimmer, scan rate, safety config or the hardware lock | API test: every `/api/media` and `/api/motion` action leaves `/api/state` output state and safety config unchanged |
| S3 | Assignment does not change live output until the pad fires | Test: assign to the playing pad while LASER ON, output bytes unchanged until `/api/cue` |
| S4 | No colour above the source, and the dimmer caps all (T193) | Property test: for random recipes, every baked channel <= the element's own colour; after the filter, <= dimmer x 65535 |
| S5 | Adversarial motion is still blanked: a single animated dot, a 1% draw-on head, a trace window on a tiny shape, a dot parked in a keep-out zone | Mock-cube test: dwell guard, hot-spot guard and keep-out blank as they do for `.ild` in T188 |
| S6 | Frames over 8,000 points refused; over 1,000 or under 20 Hz warned | Unit tests on `bake()` |
| S7 | Loading a show with media blacks out and stays DISARMED; missing media plays blank | Show-file round trip with one missing id |
| S8 | Hardware lock unchanged: a lock appearing while a motion cue plays blacks out within 500 ms | Re-run the T195 lock test with a motion pad active |
| S9 | Space and Esc black out from the picker and the editor, with focus in a text field | UI acceptance check |
| S10 | Existing behaviour byte-identical: today's `.ild` and `.svg` clips, Burn output for files the old parser read | Golden tests in T196 and T197 |

## 7. Decisions

Decided by Dave on 2026-12-20 (DECISIONS.md L26 to L29). All four took the recommended option.

| # | Decision | Options | Decided | Why | Tradeoff |
|---|---|---|---|---|---|
| M1 | XML reading for the SVG document model | A. Extend the hand-rolled tag scanner. B. `roxmltree` 0.21 (MIT OR Apache-2.0, pure Rust, read-only tree, one small dep `memchr`) | ✅ B | A real tree is needed for `<g>`, inheritance, `href` targets and nested SMIL; a hand-rolled one is where G2 to G4 came from | One new dependency; keeps the "pure-Rust parsers" rule. Licence and version checked before merge (T197): `roxmltree` 0.21.3 MIT OR Apache-2.0, `memchr` 2.8.4 Unlicense OR MIT as of 2026-12-20 |
| M2 | Bake vs live evaluation | A. Bake at import (frames cached). B. Evaluate motion every engine frame | ✅ A | Deterministic, testable with golden hashes, zero cost in the render path (T45 budget) | Tempo-synced motion waits; the recipe is kept so B can come later behind the same item |
| M3 | Where the library lives | A. Per-user app data dir, `--media-dir` override. B. Inside the repo checkout | ✅ A | Media is show content, not code; keeps the repo clean on Nick's PCs | Moving a show between machines needs the media copied too. **Open:** pull the `.lccz` bundle (section 9) forward if shows move between machines often |
| M4 | Assigning media to the pad that is playing | A. Pending until next fire. B. Swap immediately. C. Only through Blind | ✅ A | A library click is never a live cue change; Blind still works for staged edits | One extra press to see the new content live |

## 8. Build order

Rows T196 to T209 in `TASKS.md`, owner CLOUD (engine lane for `src/*.rs`, UI
lane for `src/ui`, Gate 3 lane for tests). Each row is a vertical slice that
keeps main green.

| Step | Rows | Ships |
|---|---|---|
| 1. Fix the import path | T196, T197 | Stable sequence normalization, real SVG parser (curves, transforms, groups, shapes, styles) |
| 2. Library and pads | T198, T199, T200 | Media library on disk, any pad plays media, show files reference it, playback modes |
| 3. Picker UI | T201 | Clips tab becomes the picker |
| 4. Converter engine | T202, T203, T204 | Bake from recipe, SMIL subset, 25 kpps rendering rules and dry-run warnings |
| 5. Editor UI | T205 | Motion editor on the stage with timeline |
| 6. Acceptance | T206, T207 | Safety invariants S1 to S9 and UI checks; Gate 3 rerun |
| 7. Docs | T208 | OPERATOR.md and README sections |
| 8. Bench (after the lock is cleared) | T209 | One motion cue on the cube in the next bundled NICK-HANDS session |

## 9. Later (not v1)

| Item | Why later |
|---|---|
| Hatch or raster fill of SVG fills | v1 scope rule; T148 raster is queued separately for Burn |
| CSS `@keyframes` and Lottie JSON import | Larger parsers; SMIL + recipe cover the v1 looks |
| `<text>` layout with fonts | Needs font shaping; convert text to paths before import |
| Live (non-baked) motion with tempo or OSC parameters | Needs M2 B; the kept recipe is the seam |
| `.lccz` show bundle with media inside | Needs a zip writer; `MediaRef` names make missing media visible meanwhile. Candidate to pull forward (M3 caveat) if shows move between machines often |
| Export a motion item to `.ild` (Format 5) | Interop with other laser software; needs an ILDA writer |
| OSC `/lasercube/media/<id>` | Pads already cover cue triggering |

## Change log

| Version | Date | Change |
|---|---|---|
| v2 | 2026-12-20 | Dave decided M1 to M4 (all recommended options); Pending badge wording and reassign behaviour added to 4.4; roxmltree licence check noted; `.lccz` pull-forward left open. |
| v1 | 2026-12-20 | First version, from main at 7e309cb. |
