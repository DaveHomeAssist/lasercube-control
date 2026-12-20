---
title: SVG import overhaul (T196, T197, T200)
version: 1
date: 2026-12-20
status: built on branch claude/project-thread-165vtg, waiting for Dave's review and merge
base: main at b37072d
---

# SVG import overhaul plan v1

This plan covers TASKS rows **T196** (whole-sequence scaling), **T197** (SVG
document model) and **T200** (playback modes). It does not cover the media
library (T198, T199), the picker UI (T201) or the motion bake (T202 to T205).
Those rows build on this work and are unchanged. Dave decided 2026-12-20:
**in-tree XML reader, no new dependency** (this replaces the `roxmltree` part
of M1 / L26 for now; `roxmltree` can replace the reader later behind the same
boundary).

## 1. Current path (main at b37072d)

```
Clips tab file input ─► POST /api/clip {action:"load", files:[base64]}
   └► clip::load_clip ─► per file: svg_path::parse_svg_polylines(text, 0.5)
                          └► clip::svg_show_frame(polylines, 500)  (T81 order, T88 dwell)
   └► Clip { frames, fps, warnings }  ─► engine Src::Clip ─► frame_at(t)
         ─► effects::apply_effects ─► crossfade ─► SafetyFilter::apply ─► DAC / simulator
Forge SVG textarea ─► POST /api/burn {svg} ─► parse_svg_polylines(svg, 0.35) ─► burn planner
Blind ─► blind::set_svg ─► parse_svg_polylines(svg, 0.35)
```

## 2. Reproduced on b37072d (probe evidence, 2026-12-20 04:45 UTC)

Probes call the real `parse_svg_polylines` and `load_clip`.

| # | Probe | Result on b37072d | Class |
|---|---|---|---|
| G1 | 2-file sequence, square at x=10 then x=60, viewBox 100x100 | Both frames normalized to -0.5..0.5; motion erased | Verified defect |
| G2 | `M0,0 C0,100 100,100 100,0 L100,50` | Curve dropped, line 0,0 to 100,50 drawn instead | Verified defect (wrong geometry, no warning) |
| G2 | Path of only `Q` | "No supported SVG vector primitives found" | Verified defect |
| G3 | `L1e2,0` | Read as points 1 and 2 | Verified defect |
| G3 | `L100-50` | Point collapses to 0,0 | Verified defect |
| G4 | `<circle>` | Refused (nothing found) | Unsupported feature |
| G4 | `<g transform="translate(100,0)">` | Transform ignored, shapes overlap | Verified defect (wrong placement, no warning) |
| G4 | `style="stroke:#f00"`, `stroke="red"`, stroke inherited from `<g>` | All full white | Verified defect |
| G5 | Clips tab Loop checkbox | `checked disabled`, read by nothing; engine always loops | Verified: control not wired |
| C1 | Unreadable stroke colour | Falls back to full white (all three diodes), no warning | Verified defect (dimmer still caps) |
| N1 | `<rect rx="5" x="10">` | `attr_str` finds `x="` inside `rx="`, so x reads 5 | New verified defect |
| N2 | Shapes inside `<defs>`, `<clipPath>`, comments | Drawn as artwork | New verified defect |

No finding was stale: `git diff 9e30a4e..b37072d -- src` is empty.

## 3. Research summary

| Topic | Authority | What it requires | Our choice |
|---|---|---|---|
| Path grammar | [SVG 2 Paths 9.3.9](https://www.w3.org/TR/SVG/latest/paths.html#PathDataBNF) | Numbers with sign, fraction, exponent; separators optional where unambiguous; flags are single `0`/`1` chars; implicit repeat; extra pairs after M are lineto | Full grammar, f64 |
| Path errors | [SVG 2 Paths 9.5.4](https://www.w3.org/TR/SVG/latest/paths.html#PathDataErrorHandling) | Render up to (not including) the command with the first error | Same, plus a warning naming the offset |
| After Z | [SVG 2 Paths 9.3.4](https://www.w3.org/TR/SVG/latest/paths.html#PathDataClosePathCommand) | Next subpath starts at the closed subpath's start | Same |
| Arcs | [SVG 2 Implementation Notes B.2.4, B.2.5](https://www.w3.org/TR/SVG2/implnote.html) | rx or ry 0 is a line; abs radii; scale up by sqrt(Lambda) when too small; endpoint to center conversion | Same, then split into cubic pieces of at most 90 degrees |
| Transforms, viewBox | [SVG 2 Coordinate Systems](https://www.w3.org/TR/SVG/coords.html) | Nested transforms post-multiply; viewBox zero size disables rendering, negative is an error; preserveAspectRatio default `xMidYMid meet` | Same for nested `<svg>` and `<symbol>`-via-`<use>` |
| Paint | [SVG 2 Painting](https://www.w3.org/TR/SVG/painting), [CSS Fill and Stroke 3](https://www.w3.org/TR/fill-stroke/) | `stroke` initial `none`, `fill` initial black; invalid values ignored | Laser rules in section 5 (a laser draws lines; it cannot fill) |
| Colour | [CSS Color 4](https://www.w3.org/TR/2026/CRD-css-color-4-20261101/), [MDN named colors](https://developer.mozilla.org/docs/Web/CSS/named-color) | hex 3/4/6/8, `rgb()`/`rgba()`/`hsl()`, 148 keywords, `currentColor`, `transparent` | All of these |
| Existing approach | [usvg README](https://docs.rs/crate/usvg/0.48.1/source/README.md) | Resolve CSS, `use`, nested `svg`, transforms, convert shapes to paths, drop invalid elements; no animation | Same simplification steps, written in-tree (no new crates) |
| Flattening | Wang's formula (as used by [lyon_geom](https://docs.rs/crate/lyon_geom/1.0.1/source/src/lib.rs)) | Uniform subdivision count from second differences bounds chord error | Tolerance 0.001 of the frame extent (about 2 DAC steps) |

## 4. Supported subset after the overhaul

| Area | Supported | Not supported (explicit warning, element skipped) |
|---|---|---|
| XML | Elements, attributes (`"` and `'`), the 5 named entities, numeric entities, comments, CDATA, `<?xml?>`, DOCTYPE without an internal subset, namespace prefixes | DOCTYPE with `<!ENTITY>` (refused: no entity expansion), unknown entities (refused) |
| Elements | `svg` (nested too), `g`, `a`, `path`, `line`, `polyline`, `polygon`, `rect` (incl. `rx`/`ry`), `circle`, `ellipse`, `use` (to any id, incl. `symbol`), `style` | `text`, `tspan`, `image`, `foreignObject`, `script`, `switch` children beyond the first, `marker`, `pattern`, `mask`, `clipPath`, `filter` effects |
| Not drawn (by spec) | `defs`, `symbol` (except via `use`), `clipPath`, `mask`, `marker`, `pattern`, gradients, `title`, `desc`, `metadata` | |
| Path | All of `MmLlHhVvCcSsQqTtAaZz` | |
| Transforms | `matrix`, `translate`, `scale`, `rotate(a[,cx,cy])`, `skewX`, `skewY`, lists, nesting, viewBox + preserveAspectRatio on nested `svg` / `symbol` | Invalid transform list: element skipped with a warning |
| Style | Presentation attributes, `style=""`, `<style>` rules with `*`, `tag`, `.class`, `#id`, `tag.class` selectors (specificity order), inheritance of `stroke`, `fill`, `*-opacity`, `color`, `visibility`; `opacity`; `display:none` | Other selectors (descendant, attribute, pseudo): rule skipped with a warning; `!important` ignored |
| Paint | Colours as above, `none`, `currentColor`, `url(#gradient)` uses the first stop colour (warning), `url(#x) fallback` | Patterns: fallback or skipped |
| Units | unitless, `px`, `mm`, `cm`, `in`, `pt`, `pc` (CSS 96 dpi) | `%`, `em`, `ex`: element skipped with a warning |

## 5. Laser paint rules

A laser draws strokes; it cannot fill. Per drawable element, after the cascade:

1. `stroke` is a colour: draw the outline in it, times `stroke-opacity` times inherited `opacity`.
2. Else `fill` is a colour that the file set: draw the outline in the fill colour (times `fill-opacity` and `opacity`), warning "N filled shapes drawn as outlines (hatch and raster fill are not in v1)".
3. Else nothing set either (the file left both at their defaults): draw white, warning "N shapes have no stroke colour and are drawn white". This keeps today's behaviour for plain line art.
4. `stroke:none` and `fill:none`, `display:none`, `visibility:hidden`, opacity 0: not drawn.
5. An unreadable colour is ignored like any invalid CSS value (so the inherited or initial value applies), and warns "unreadable colour 'X' ignored". It is no longer silently full white.
6. A colour that resolves to black is kept black (invisible on a laser), warning "N black shapes will not be visible". No silent recolouring.

Opacity only scales colour down. No rule can raise any channel above the
authored colour; the SafetyFilter and dimmer cap still apply after.

## 6. Framing (whole-sequence scaling, T196)

| Mode | Mapping | Default for |
|---|---|---|
| `content` | One mapping from the union of drawn bounds over every SVG in the clip, centred, largest side to +/-0.5 (Show) or +/-0.35 (Forge) | Every clip (a single still maps exactly as before) |
| `viewbox` | Root `viewBox` (else `width`/`height`) of the first file, `xMidYMid meet`, same for every file | Opt-in: `/api/clip` `framing:"viewbox"` |

`content` keeps today's single-file output (golden tests) and fixes G1, since
motion inside the sequence survives. `viewbox` keeps absolute placement for
art that enters from off-canvas. Spec v2 section 5.5 named viewBox first; this
plan defaults to `content` for compatibility and records the deviation.

## 7. Playback (T200)

`Playback` = `loop` (default, today), `once` (blank after the last frame),
`hold` (stay on the last frame), `ping_pong` (forward then back, ends not
repeated). `/api/clip` takes `playback` on `load` and a new `playback` action;
`rate` keeps the mode. The Clips tab Loop checkbox becomes a Playback select,
enabled when a clip is loaded. Single-frame clips ignore the mode except
`once`, which blanks after one frame period.

## 8. Ordered steps and acceptance

| Step | Work | Acceptance | Depends on |
|---|---|---|---|
| 1 | Golden capture: 5 compat fixtures through the old parser (exact f32 bits, both half extents, plus the 500-point Show frame) | Files in `tests/fixtures/svg/golden/` | none |
| 2 | `src/svg_xml.rs` strict XML reader with limits | Unit tests: entities, CDATA, comments, DOCTYPE, mismatched tags, duplicate attributes, depth and size limits, a fuzz loop that never panics | 1 |
| 3 | `src/svg_doc.rs`: cascade, transforms, shapes, path grammar, arcs, flattening, paint rules, warnings | Probe tests G2 to G4, N1, N2, C1 give the correct geometry and colours; spec grammar cases; malformed inputs give errors or warnings, never panics | 2 |
| 4 | `svg_path::parse_svg_polylines` wraps `svg_doc`; new `parse_svg` returns warnings | Golden: all 5 fixtures match the old output (polylines and Show frame) | 3 |
| 5 | `clip::load_clip` shared framing (T196), warnings into `Clip.warnings`; Forge load notes carry warnings | G1 probe: the square moves; single files unchanged | 4 |
| 6 | Playback modes in `clip.rs`, `/api/clip`, Clips tab select (T200) | Unit tests per mode; UI acceptance check selects Once and sees blank after the last frame | 5 |
| 7 | Safety: an SVG clip still passes effects then SafetyFilter; adversarial SVG (one-point path, black art, huge coordinates, deep nesting, `use` cycles) | Integration tests on the existing harness; no change to any limit | 5 |
| 8 | Full checks: `cargo build --release`, `cargo test --all-targets`, `cargo clippy --all-targets`, `node scripts/ui_acceptance.js`, `scripts/package-macos.sh` is macOS-only (CI) | All recorded with real output in `docs/verification/svg-import-overhaul-12-20/` | 1 to 7 |

## 9. Migration impact

| Change | Who sees it | Risk |
|---|---|---|
| Curves, circles, ellipses, rounded rects, transforms now drawn | Clips and Forge | Artwork that used to come out as broken lines now comes out right. A Forge job from the same file has more path length, so job time grows (T108 start check still refuses over the limit) |
| Named, `style`, inherited and CSS colours now read | Clips and Forge | Art that was full white now shows its real colour (usually less total power). Dimmer cap unchanged |
| `defs`, comments, `clipPath` contents no longer drawn | Clips and Forge | Correct per spec |
| `rx` no longer misread as `x` | Clips and Forge | Correct per spec |
| SVG sequences share one mapping | Clips | Motion appears; a frame that is smaller than the sequence's union no longer fills the frame |
| `line` with missing coordinates defaults them to 0 | Clips and Forge | Per spec; old parser skipped such lines |
| Show files | none | Clips are not in `.lcc` files |
| Safety limits, arming, output path | none | Not touched |
