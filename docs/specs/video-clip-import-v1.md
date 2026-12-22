---
title: Video clip import into Laser Live
version: 1
date: 2026-12-21
status: current
source: written in the repo (cloud task "Spec and build importing converted clips")
---

# Video clip import into Laser Live v1

An operator converts a local movie in the standalone Clips / Video tool
(`tools/video_sim/`), exports a Laser Live clip file, then imports and plays
that clip in Laser Live. Conversion stays in the standalone tool. Laser Live
never decodes video, never runs FFmpeg, and never talks to the converter
process.

This spec is the import contract. It sits beside:

- [video-to-laser-v1.md](video-to-laser-v1.md) (T210 to T223): conversion,
  private `.preview` snapshots, simulator isolation. T217 shared-library
  persistence stays blocked on T198 / T199 / T201.
- [media-picker-and-svg-motion-spec-v2.md](media-picker-and-svg-motion-spec-v2.md)
  (T198 / T199 / T201): one frame contract (`Clip`), library on disk, any pad
  plays media, picker UI. Those rows are still todo on `main`.

Do not invent a second frame schema or a side door around the Clip Player.

## 1. Reconciliation

| Existing piece | What this spec does |
|---|---|
| Clip Player (`src/clip.rs`, pad 10, `/api/clip`) | Imported video clips become a `Clip` and play through `Src::Clip` then `apply_effects` then `SafetyFilter::apply`. Same path as `.ild` and `.svg`. |
| T198 media library | Video items persist with the T198 disk layout (`index.json`, `<id>/source/`, atomic rename, `--media-dir` / `LASERCUBE_MEDIA_DIR`). Kind is `Video`. ILD / SVG import into that library stays T198. |
| T199 any-pad media | Until T199 lands, a video clip plays on the Clip Player pad (10) only. Assignment to other pads waits for T199. |
| T201 Media Picker | Until T201 lands, the Clips tab gains Import video clip, a saved-clip list, Load, Play, and Assign to Clip Player. The full picker UI stays T201. |
| T217 private `.preview` | `.preview` files stay the converter's offline snapshot. Laser Live also accepts a valid `.preview` so an operator can import an older save. New work uses `.llvclip`. |
| T217 shared library | Shared picker persistence for video remains T217. This spec stores video items in the T198 folder so T217 can adopt them without a format change. |
| T200 playback modes | The export file stores `playback`. Until T200, Laser Live plays imported clips as Loop, matching today's Clip Player. |

Simulator isolation from video-to-laser-v1 section 2 still holds for the
converter: it has no engine, no DAC, no Apply. Import is an explicit operator
action in Laser Live after the file exists on disk.

## 2. Converter export format

### 2.1 File

| Field | Value |
|---|---|
| Extension | `.llvclip` |
| Encoding | UTF-8 JSON, no NaN, sorted keys, compact separators (same `encode()` as `.preview`) |
| Format id | `"lasercube-video-clip"` |
| Version | `1` |
| Size cap | 5 MiB decoded (fits the existing 8 MiB HTTP body after base64) |

`.preview` remains content-addressed (`<sha256>.preview`) in
`~/.laser-live-video-preview`. Export for Laser Live writes a named `.llvclip`
the operator chooses. Export never mutates the `.preview` snapshot.

### 2.2 Document

```json
{
  "format": "lasercube-video-clip",
  "version": 1,
  "name": "logo",
  "fps": 25,
  "playback": "loop",
  "converter": "video_sim",
  "source": "<64 lowercase hex SHA-256 of the source movie>",
  "start": 0,
  "end": 10000000,
  "recipe": { "width": 320, "look": "Colour Outline", "threshold": 100, "blur": 1.0, "detail": 1.25, "stability": 0.25 },
  "frames": [
    {
      "points": [[0, 0, 255, 0, 0, 1]],
      "kept": 1,
      "warning": ""
    }
  ]
}
```

| Field | Rule |
|---|---|
| `name` | Operator label, 1 to 40 characters after trim, no control characters |
| `fps` | Integer 10, 15, 20, 25 or 30 (converter `RATES`) |
| `playback` | `loop`, `once`, `once_hold`, or `ping_pong` |
| `source` | 64 lowercase hex digits |
| `start`, `end` | Integer microseconds, `0 <= start < end`, duration at most 10 s |
| `recipe` | Same keys and ranges as the converter `DEFAULT` recipe |
| `frames` | Length equals `ceil((end-start) * fps / 1e6)`, at most 300 |
| point | `[x*10000, y*10000, red8, green8, blue8, lit]`, all integers. `abs(x), abs(y) <= 10000`, colours 0 to 255, `lit` 0 or 1 |
| points per frame | At most 500 (converter budget) |
| `kept` | Integer 0 to 32 |
| `warning` | `""`, `"complexity limit"`, `"reduced"`, or `"no path fits"` |

A `.preview` file is accepted when it passes the converter `validate()` rules.
Its clip name defaults to the file stem (truncated to 40 characters). Its fps
is `rate`. Playback defaults to `loop`.

Unknown `format` or `version` is refused. Extra keys on a `.llvclip` are
refused. Extra diagnostic keys already allowed on `.preview` frames (`specks`,
`filtered`, `rank_drops`, `budget_drops`) stay allowed.

### 2.3 Converter workflow

1. Convert as today.
2. Set Clip name (defaults to the MP4 stem).
3. Choose **Export for Laser Live**. The tool validates, writes a temp file in
   the destination directory, fsyncs, then renames onto the `.llvclip` path.
4. **Save preview** still writes the private `.preview` snapshot.

The converter still cannot open Laser Live, fire a cue, or send frames.

## 3. Laser Live import

### 3.1 What is imported

Laser Live reads baked points only. It does not re-trace, re-colour, or
re-time the movie. Point mapping:

- `x = x_i / 10000`, `y = y_i / 10000` (converter space is already `-1..=1`)
- `lit = 0` or all colour channels 0: `LaserPoint::blanked`
- otherwise `r,g,b = channel8 * 257`, intensity `65535` (same 8-bit to 16-bit
  scale as ILDA)

The loaded `Clip` keeps the file name, frame count, fps from the file, and
warnings copied from non-empty frame `warning` strings (unique, first 8).

### 3.2 Limits (refuse, do not truncate)

| Limit | Value |
|---|---|
| Files per import | One `.llvclip` or `.preview`. Mixing with `.ild` / `.svg` is refused |
| Decoded bytes | 5 MiB |
| Frames | 1 to 300 |
| Points per frame | 500 |
| HTTP body | Existing 8 MiB cap |
| Library items | 512 |
| Library source bytes | 64 MiB |

Empty frames become one blanked point, matching `.ild` / `.svg` load.

### 3.3 API

All `POST` routes go through `check_request()` (Host, Origin, JSON content
type). `/api/blackout` and `/api/disarm` stay exempt.

| Route | Body | Result |
|---|---|---|
| `POST /api/clip` | `{ "action": "load", "files": [{ "name", "data" }] }` | Existing load. A `.llvclip` or `.preview` file becomes the Clip Player clip. Video load uses the file fps, not the request fps. On success the clip is also stored in the library (idempotent by content id). |
| `GET /api/media` | | `{ items, dir, used_bytes, limit_bytes }` for stored video items |
| `POST /api/media` | `{ "action": "load", "id" }` | Load a stored video item into the Clip Player. Does not fire the pad and does not arm. |
| `POST /api/media` | `{ "action": "delete", "id" }` | Remove a stored item. Refused while that item is the loaded clip. |
| `POST /api/media` | `{ "action": "assign", "id" }` | Load the item and select pad 10 (Clip Player). Does not arm and does not press LASER ON. |

`/api/clip` `play`, `fps` and `clear` stay as they are. Play still fires pad 10.

Import, load, assign and delete never change arm state, dimmer, scan rate,
safety config, or `PAUSE.json`.

Blind: `/api/clip` load of a video file stages on the Blind clip copy, same as
`.ild` / `.svg`. Library writes happen only for a live (non-Blind) load.

### 3.4 Library on disk (T198 layout, video items)

```
<media dir>/
  index.json                 { "format": "lasercube-media", "version": 1, "items": [ ... ] }
  <id>/source/<file>         original .llvclip or .preview bytes
```

- `--media-dir PATH` and `LASERCUBE_MEDIA_DIR`. Default
  `$HOME/.lasercube-control/media` on macOS and Linux,
  `%APPDATA%\lasercube-control\media` on Windows. Never a hardcoded user path.
- Item id: first 12 hex chars of SHA-256 over the source bytes.
- `index.json` is written to a temp file and renamed. A corrupt index is moved
  to `index.bad-<utc>.json` and an empty library starts.
- Re-import of the same bytes returns the existing item (idempotent).
- Missing source on load: refuse with the item name. Playback of a clip
  already in memory is unchanged.

ILD and SVG files are not written to this library in this spec (T198).

### 3.5 Threading

Parsing and library I/O run on the HTTP worker, never on the 4 ms frame-build
/ feeder path. The feeder only reads the already-built `Clip` through
`frame_at`. Conversion and movie decode stay in the standalone converter.

## 4. Playback and safety

```
Clip.frame_at(t) -> apply_effects (T131) -> crossfade (T125) -> SafetyFilter::apply
```

`src/safety.rs` is unchanged. Every imported frame is filtered at play time:
keep-in, keep-out, dimmer cap (T193), dwell guard, hot-spot guard.

Invariants:

| # | Rule |
|---|---|
| S1 | Import never arms and never sends `SET_OUTPUT(1)` |
| S2 | Import never raises brightness above the operator dimmer |
| S3 | USB reconnect stays DISARMED |
| S4 | Space and Esc stay Blackout, including with focus in Clips fields |
| S5 | The converter process still has no route to the engine |
| S6 | Hardware lock `PAUSE.json` is not read or written by import |

This work is simulator-verified. It is not a live-output qualification.

## 5. Operator UI

Clips tab, existing `av-theme.css` tokens only (Stage Slate dark, Warm Paper
light, DM Sans):

- File picker accepts `.ild`, `.svg`, `.llvclip`, `.preview`
- **Import video clip** opens that picker filtered to `.llvclip,.preview`
- Saved video clips list: name, frames, fps; **Load**, **Assign to Clip Player**, **Delete**
- Play / Stop / clip rate stay as today
- List scrolls inside the Clips pane. Page does not scroll (`100dvh`)

## 6. Tests

- Converter: export round-trip, atomic write, size cap, name rules, `.preview` unchanged
- Laser Live unit: valid import, colour and blank mapping, rejections (size, frames, points, mix, bad JSON)
- Library: idempotent import, atomic index, corrupt index moved aside, limits
- Playback: imported frames go through `SafetyFilter`; import leaves DISARMED
- CSRF: `POST /api/media` requires Host, Origin, JSON
- UI acceptance: import a fixture `.llvclip`, Play selects pad 10, Space/Esc black out
- Round-trip: converter export -> `/api/clip` load -> play

## 7. Out of scope

- Building T196 to T201 in full
- Live Resolume ingest into Laser Live
- Movie upload or FFmpeg inside Laser Live
- Hardware output
- Changing `src/safety.rs`

> **Superseded in part, 2026-12-22 (T198, T199, T201, L37).** Media is no longer limited to pad 10, and the picker replaced the saved clip list and **Import video clip**. `POST /api/media` `assign` still selects pad 10; `POST /api/cue_media` points any pad at an item. Delete is refused while a pad uses the item. Library imports also run in Blind. The export format in section 2 is unchanged.

## Change log

| Version | Date | Change |
|---|---|---|
| v1 | 2026-12-21 | First version. Converter `.llvclip` export, Clip Player import, T198-layout video library, T217 private snapshots unchanged. |
