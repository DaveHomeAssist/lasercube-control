# Specs

Every version of a spec is its own file and is never edited after it is
superseded. A new version is a new file with the next number, a header
(version, date, status, source) and a new row at the top of the spec's change
log. The older file's status changes to "superseded by vN"; nothing else in it
changes.

## Laser Live UI spec

Source: Claude Doc "Laser Live UI spec v3" (v4 was written in the repo; the doc still reads v3),
<https://claude.ai/artifact/RGVF5apPyBdizvfNhTu5KL> (doc id
`c484e3bc-ad30-4274-8ec9-f863f74e72b7`). The files below are verbatim copies of
the doc's revisions up to v2; v3 was written in the repo first and the doc
was updated to match. The doc stays the working copy.

| Version | Date | Status | File | Doc revision | Summary |
|---|---|---|---|---|---|
| v6 | 2026-12-22 | current | [laser-live-ui-spec-v6.md](laser-live-ui-spec-v6.md) | none yet (written in the repo) | Controls in reach: dimmer pinned, settings dock in five tabs, position pad, Move tool on the preview. Safety unchanged. |
| v5 | 2026-12-22 | superseded by v6 | [laser-live-ui-spec-v5.md](laser-live-ui-spec-v5.md) | none yet (written in the repo) | Finish pass from Dave's audio-mixer screenshots: near-black layered panels, glowing faders and keys, cue pads as channel cards, master ring knob and RGB LED meters, glossy Blackout, bottom status bar. Layout and safety unchanged. |
| v4 | 2026-12-21 | superseded by v5 | [laser-live-ui-spec-v4.md](laser-live-ui-spec-v4.md) | none yet (written in the repo) | Mode switch leaves Blind only through Apply, Discard or Keep editing; Live/Forge switch keeps Blind and says so; in-page questions, never `confirm()`; amber late heartbeat while disarmed; Cube mode with no cube says why and what to do; Blind strip never squeezes the Output filter. |
| v3 | 2026-12-18 | superseded by v4 | [laser-live-ui-spec-v3.md](laser-live-ui-spec-v3.md) | 7 | Gaffer dropped. Describes the console as built: AV Stage Slate with Warm Paper light, DM Sans and IBM Plex Mono. Places the Output filter, Show file and Session log in a settings dock under the rack tabs; keeps the Lock readout; Laser On stays magenta, apart from Blackout red; Blind violet; 56 px Arm, Laser On and pads. |
| v2 | 2026-12-18 | superseded by v3 | [laser-live-ui-spec-v2.md](laser-live-ui-spec-v2.md) | 6 | Rebuilt on the AV by Dave design system (Gaffer dark theme tokens), suite fonts, colors, spacing and control sizes; Live green, Forge blue, Blind violet. |
| v1 | 2026-12-18 | superseded by v2 | [laser-live-ui-spec-v1.md](laser-live-ui-spec-v1.md) | 1 | First draft: pro show-control look with its own palette and the teal, violet and orchid mode colors. |

How the doc got here (from the doc's revision history, 2026-12-18):

- Revision 1: v1, first draft.
- Revisions 2 to 4: the AV by Dave rewrite (target, type, color, spacing,
  "What stays", Blind Apply color) went in while the title still read "v1".
  This is why the version was not bumped at first; see
  [DECISIONS.md](../DECISIONS.md) L20.
- Revision 5: title renamed to v2.
- Revision 6: "Version 2" line and the Change log section added.

Known leftovers in v2, settled in v3: the Stage section said "orchid" for
the Blind frame while the Color section said violet (v3: violet); v2 asked for
52 px buttons in one place and 56 px in two others (v3: 56 px); v2 had no place
for the Output filter, Show file or Session log, and no Lock readout. The code
never used Gaffer; see [DECISIONS.md](../DECISIONS.md) L22 and note 1.

The read-only review of the code against v2 (gap list v1, 2026-12-18) is
kept outside the repo.

## Media Picker and SVG Motion Converter spec

Written in the repo. Build rows T196 to T209 in `TASKS.md`; decisions M1 to M4
logged in `docs/DECISIONS.md` L26 to L29.

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v2 | 2026-12-20 | current | [media-picker-and-svg-motion-spec-v2.md](media-picker-and-svg-motion-spec-v2.md) | Dave's M1 to M4 decisions (L26 to L29); Pending badge says what the next fire plays and clears on reassign; `.lccz` pull-forward left open. |
| v1 | 2026-12-20 | superseded by v2 | [media-picker-and-svg-motion-spec-v1.md](media-picker-and-svg-motion-spec-v1.md) | Media library any pad can play, picker in the Clips tab, SVG motion converter (recipe tracks + SMIL subset) baked to 25 kpps frames through effects then SafetyFilter; SVG import gaps G1 to G6 found and queued first. |

## Video clip import spec

Written in the repo. Build row T244. Decision L34.

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-21 | current | [video-clip-import-v1.md](video-clip-import-v1.md) | Converter `.llvclip` export, Laser Live Clip Player import, T198-layout video library. T217 private `.preview` snapshots stay frozen. T198/T199/T201 remain the shared picker. |

## Bug reporting, diagnostics and flight recorder

Written in the repo for the v1 review branch. Decision L33.

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-21 | current | [bug-reporting-flight-recorder-v1.md](bug-reporting-flight-recorder-v1.md) | 60-second flight recorder, frozen fault snapshots, disk-backed report history, Diagnostics panel and independent `/report` recovery page. Offline only. |

## In-app updates spec

Written in the repo. Replaces the scope of T189 once Dave approves it.
U1 is decided (L40); U2 to U4 are open in [DECISIONS-PENDING.md](../DECISIONS-PENDING.md).

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-22 | proposed, nothing built | [in-app-updates-v1.md](in-app-updates-v1.md) | Signed update feed, status bar badge, then **Update and restart** for the Windows installer, Windows portable ZIP and macOS app. Waits while armed, lit or in a show; never changes an existing `PAUSE.json`; keeps the previous version to go back to. |

## Video studio

Decision L39.

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-22 | current | [video-studio-v1.md](video-studio-v1.md) | The video converter inside Laser Live: movie in, library clip out. Supersedes the file part of video-to-laser-v1. |

## Menu system and Inputs panel

Written in the repo. Approved by Dave 2026-12-23, Inputs first. N2 and N3 in the file are still open.
Mockup: [prototypes/menu-system-v1](../../prototypes/menu-system-v1/index.html).

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-23 | approved, not built | [menu-system-v1.md](menu-system-v1.md) | One menu bar, one Setup area, and Inputs pages for OSC, DMX and MIDI. Navigation never changes the output or the mode; Blackout works with any menu or list open. |

## Watch remote

Written in the repo. W1 is decided (L47); W2 and W3 are open.
Drawing: [prototypes/watch-remote-v1](../../prototypes/watch-remote-v1/index.html).

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-27 | approved 12-28, engine and Apple apps built (T277, T278), no real watch tried yet | [watch-remote-v1.md](watch-remote-v1.md) | Apple Watch first, then Wear OS, through the phone to a separate paired listener. Blackout, Disarm, cues, GO, level and status. Cannot arm or turn the laser on. |

## Show tools: effect rack, preview recorder, point budget helper

Written in the repo. Three features Dave asked to have specced on 2026-12-20
("with the other nine") that were missed until the 2026-12-29 history review.
Nothing is built until Dave says so. RC1 and PB1 are open in
[DECISIONS-PENDING.md](../DECISIONS-PENDING.md).
Drawing: [prototypes/show-tools-v1](../../prototypes/show-tools-v1/index.html).

| Version | Date | Status | File | Summary |
|---|---|---|---|---|
| v1 | 2026-12-29 | proposed, nothing built | [effect-rack-v1.md](effect-rack-v1.md) | A panel of knobs for the five effects the engine already has, stacked per cue. Speed changes stop jumping. |
| v1 | 2026-12-29 | proposed, nothing built | [preview-recorder-v1.md](preview-recorder-v1.md) | Record the look or the exact output and save it as MP4 or GIF, no laser needed. |
| v1 | 2026-12-29 | proposed, nothing built | [point-budget-helper-v1.md](point-budget-helper-v1.md) | Marks clips that will flicker before they are fired, and simplifies the ones it can. The original is kept. |
