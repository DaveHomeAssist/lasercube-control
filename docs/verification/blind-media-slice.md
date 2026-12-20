# Blind playback and session media preview

Local work based on e6541b0f8c9634cbd9ae5e63246f4c8d63219824. No change to the app bundle.
The Blind clock inherits the live start once, then resets on staged load and play.
Both the counter and preview use one sample of that clock. The UI selects both fields from the edited state.

[Picker and motion plan](../specs/media-picker-and-svg-motion-spec-v2.md), T198/T201 and T202 partial.
This first slice uses a per-tab collection with a stateless POST /api/media/preview, refused in USB mode.
No assignment, show writes, persistent IDs, baked disk cache or output path.
Reload clears it. Import groups trailing numbered files, deduplicates source using Web Crypto SHA-256
and displays pre-filter frames including blank jumps. Bounds are 512 items, 64 MiB of source,
8 MiB encoded per request, 256 files and 150k points per preview, 500k points per tab.
Do not store these preview IDs in shows. Durable storage still needs canonical sequence and recipe encoding.
The single SVG preset draws paths simultaneously in document order over 1.5 s at 25 fps
and holds for 0.5 s. It has no SMIL, recipe editor, safety dry run or export. Never use these frames as output.
No independent raster or video vectorizer is specified by this plan.

## Reference and licensing

[DaveHomeAssist/CueForge](https://github.com/DaveHomeAssist/cueforge/tree/2febaf0ca0b831d14a97e865e82b170aa89b9831)
at 2febaf0ca0b831d14a97e865e82b170aa89b9831, MIT, copyright (c) 2026 Dave Robertson.
Reviewed src/renderer/components/MediaBrowser/MediaBrowser.tsx for query, pressed type filters, result count
and empty states, and src/main/mediaLibrary.ts for library indexing. Implemented these UI ideas independently
with DOM and Canvas. No CueForge code, assets, dependencies, Electron, NDI or file-system scanning reused.
Retain the copyright and MIT permission notice if substantial code is later copied.

## Local checks

Run with existing dependencies and Playwright. Use the media_picker_ui integration test only.
It binds a fresh loopback listener, with no camera, feeder, OSC or USB, and tests disarmed state.
The SVG filter test excluded below explicitly sets LaserOn, even in simulation.

    cargo test --locked --offline --lib -- clip::tests:: svg_doc::tests:: svg_xml::tests:: blind::tests:: motion::tests:: blind_clip_has_its_own_clock_and_completion media_preview_rejects_invalid_or_control_requests
    cargo test --locked --offline --test svg_import -- --skip svg_clip_frames_stay_under_the_dimmer_and_dwell_guard
    cargo test --locked --offline --test media_picker_ui -- --ignored --nocapture
    cargo clippy --locked --offline --all-targets -- -D warnings

Set NODE_PATH to an existing Playwright installation and, if necessary,
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to its locally available Chromium headless shell.
