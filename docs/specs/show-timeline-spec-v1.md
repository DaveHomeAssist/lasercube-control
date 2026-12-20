# Show timeline: design, assumptions and evidence (v1, 2026-12-20)

Status: built and tested on the simulator only, on local branch `claude/project-thread-mghhbx`. Not pushed, not merged, no TASKS.md rows claimed. Hardware: never run.

## 1. What it is

A transport for the show's existing timecode cue stack, so an operator can run a timed or stepped show without an external timecode source:

| Control | Behaviour |
|---|---|
| Play / Pause | Internal clock runs from the playhead and fires each entry as it is crossed, with the entry's own fade |
| Stop | Rewind to 0. The current look stays: BLACKOUT is the only way to go dark |
| GO | Fire the next entry with its fade and play on from there; releases a hold |
| BACK | Cut (no fade) to the entry before the active one and pause |
| Seek | Click the strip: cut to the entry at that time. Seeking never holds |
| Hold for GO | Per entry: the playhead parks at its start and the entry fires only on GO |
| Loop, Length | Loop wraps to 0 and refires the first entry. Length is automatic (last start + 10 s) or set |

## 2. How it fits the app

| Decision | Why |
|---|---|
| One cue list: `TimecodeEngine.cues` (`.lcc` `timecode_cues`) | ROADMAP "Timecode cue stacks" already owns this list (T121/T122). A second list would be a competing source of truth |
| Two clocks, never both | External MTC/OSC timecode (`--timecode`) and the internal clock drive the same list. While `--timecode` is on, Play/GO/BACK/Seek are refused (409) and a running timeline pauses. This lines up with T152's planned `TimecodeSource` seam: the internal clock is one more source |
| Cues fire through `trigger_cue_with_fade` | Same path as UI, OSC and timecode: crossfade with blanked transit (T125), effect layers (T131), then the SafetyFilter. No new render or output path |
| New entry fields are optional | `label` and `wait_for_go` default empty/false and are left out of the JSON when default, so older shows load and save byte-identical; older builds ignore the new keys |
| Separate from the T205 motion timeline | T205 (Codex lane) is a per-clip keyframe timeline inside the motion editor. This one sequences cue pads across a show. Different tab, module and data |
| UI in its own files | `src/ui/timeline.js` and `timeline.css`, served as embedded assets. `index.html` only gains a tab button, an empty panel and two tags, to keep merge conflicts with the restyle and T205 lanes small |

## 3. Safety invariants (tested)

- Never arms, never LASER ON, never writes `SafetyConfig`. The only output is a cue change through the existing cue path.
- No change to blackout, watchdog, lock (`PAUSE.json`) or SafetyFilter code. The timeline only observes the output state.
- A drop from ARMED or LASER ON to DISARMED (blackout, watchdog, USB loss, mode switch) pauses a running timeline, so the show does not keep advancing in the dark. Re-arming is the normal two-step and does not resume playback by itself.
- Plays in Show mode only. Burn mode refuses Play/GO/BACK/Seek and pauses a running timeline. Pause and Stop always work.
- No keyboard shortcuts. Space and Esc stay BLACKOUT (the QLab habit of Space = GO cannot fire a cue here). Tested.
- Entry edits are refused while Blind is on, so they cannot bypass Blind staging. Playback itself is live, like timecode.

## 4. Interfaces

| Surface | Detail |
|---|---|
| `GET /api/timeline` | Full snapshot including `entries` |
| `POST /api/timeline` | `{"action": "play" \| "pause" \| "stop" \| "go" \| "back" \| "seek" \| "settings", "position_ms"?, "loop"?, "length_ms"? (0 = auto)}`. Refusals return 409 with `error` |
| `POST /api/timeline/entries` | `{"entries": [{start_ms, cue_id, crossfade_ms, label?, wait_for_go?}]}`. Pads must exist, start <= 24 h, fade clamped to 10 s, label 40 chars, stable sort by start. 400 on refusal |
| `/api/state.timeline` | Compact block (no entries) plus `entries_rev` so the UI re-reads entries only when they change |
| OSC | `/lasercube/timeline/go`, `/back`, `/play`, `/pause`, `/stop` (no args). Share the cue rate-limit bucket. Added to `tools/osc-templates/addresses.json` |
| Session log | Source `timeline`: every command, fire (with reason, label, time, skipped count), hold, end, loop, auto-pause |

## 5. Assumptions to review

| # | Assumption | Alternative |
|---|---|---|
| A1 | Hold means "wait before firing" (QLab standby) | Fire, then wait before the next one |
| A2 | BACK cuts with no fade and pauses | Move the playhead only, fire nothing (QLab) |
| A3 | Seek cuts with no fade | Use the entry's fade |
| A4 | Stop keeps the current look | Stop fires Blank (pad 9) |
| A5 | Blackout pauses the timeline; re-arming does not resume it | Keep running dark |
| A6 | A late tick fires only the latest crossed entry (like the timecode engine) and logs how many it skipped | Fire every crossed entry in order |
| A7 | Loop and explicit length are runtime settings, not saved in `.lcc` | Add `timeline` settings to the show file |
| A8 | Firing precision is one feeder tick (16 ms) | A dedicated timer thread |

## 6. Files

| File | Change |
|---|---|
| `src/timeline.rs` | New. Pure transport state machine with injected clock, validation, 16 unit tests |
| `src/timecode.rs` | `TimecodeCueEntry` gains `label`, `wait_for_go`, `Default` |
| `src/server.rs` | `AppState.timeline`, transport/seek/settings/entries methods, `tick_timeline` in the feeder tick (step 4d), routes, OSC dispatch, state block, show load rewinds the timeline, two embedded assets |
| `src/osc.rs` | `OscCommand::Timeline(TimelineOsc)`, decoder, 1 test |
| `src/events.rs` | `EventSource::Timeline` |
| `src/lib.rs` | `pub mod timeline` |
| `src/ui/index.html` | Timeline tab, panel, tags |
| `src/ui/timeline.js`, `src/ui/timeline.css` | New. Panel, strip canvas, entry editor |
| `tests/timeline.rs` | New. 6 simulator integration tests |
| `tests/timecode.rs` | Struct literals take `..Default::default()` |
| `tools/osc-templates/addresses.json` | 5 timeline addresses |
| `scripts/timeline_acceptance.js` | New. 26 headless browser checks on spare ports 28795/29095 |

## 7. Evidence (cloud container, 2026-12-20)

| Check | Result |
|---|---|
| `cargo test` (whole suite) | 473 passed, 0 failed (baseline before the change: 451) |
| `cargo clippy --all-targets` | 0 warnings |
| `cargo build` | 0 warnings |
| `node scripts/timeline_acceptance.js` | 26/26 |
| `node scripts/ui_acceptance.js` (existing) | 121/121, no regressions |

Container note: the build links ALSA (cpal, midir). The container has the runtime `libasound.so.2` but no headers package, so the build used a local pkg-config shim pointing at it; nothing was installed. On Mickey the normal build applies.

## 8. Limitations

- Simulator only. No hardware, no live sender, no show server.
- Loop and length are not saved in the show file (A7).
- No drag-to-move entries on the strip; edits are in the table.
- No MIDI or DMX mapping for GO/BACK yet (OSC and UI only).
- Long shows: the strip shows the whole length at once, no zoom.
- The rack pane is shared with the Output filter, so on short screens the entry table needs the pane's own scroll.

## 9. Proposed TASKS rows (not added; T224+ because the video branch holds T210 to T223)

| Row | Scope |
|---|---|
| T224 | Land this branch after review: rebase on main, rerun the four checks above |
| T225 | Save loop and length in `.lcc` (optional `timeline` block, old files unchanged) |
| T226 | MIDI learn and DMX channel for GO / BACK |
| T227 | Strip zoom and drag-to-move entries |
| T228 | Fold the internal clock into T152's `TimecodeSource` seam when that lands |
