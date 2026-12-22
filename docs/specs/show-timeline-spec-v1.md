# Show timeline: design, assumptions and evidence (v1, 2026-12-20)

Status: decided by Dave 2026-12-21 (L31) and landed as T236. Simulator-verified only; never run on hardware.

## 1. What it is

A transport for the show's existing timecode cue stack, so an operator can run a timed or stepped show without an external timecode source:

| Control | Behaviour |
|---|---|
| Play / Pause | Internal clock runs from the playhead and fires each entry as it is crossed, with the entry's own fade |
| Stop | Rewind to 0 and fire the show's Blank pad (pad 9 by default) as a cut. Pause is the control that keeps the look |
| GO | Fire the next entry with its fade and play on from there; releases a hold |
| BACK | Cut (no fade) to the entry before the active one and pause |
| Seek | Click the strip: cut to the entry at that time. Seeking never holds |
| Hold for GO | Per entry: the playhead parks at its start and the entry fires only on GO |
| Loop, Length | Loop wraps to 0 and refires the first entry. Length is automatic (last start + 10 s) or set. Both are saved in the `.lcc` file |

## 2. How it fits the app

| Decision | Why |
|---|---|
| One cue list: `TimecodeEngine.cues` (`.lcc` `timecode_cues`) | ROADMAP "Timecode cue stacks" already owns this list (T121/T122). A second list would be a competing source of truth |
| Two clocks, never both | External MTC/OSC timecode (`--timecode`) and the internal clock drive the same list. While `--timecode` is on, Play/GO/BACK/Seek are refused (409) and a running timeline pauses. This lines up with T152's planned `TimecodeSource` seam: the internal clock is one more source |
| Cues fire through `trigger_cue_with_fade` | Same path as UI, OSC and timecode: crossfade with blanked transit (T125), effect layers (T131), then the SafetyFilter. No new render or output path |
| New fields are optional | Entry `label` and `wait_for_go`, and the show-level `timeline` block (`loop`, `length_ms`), are left out of the JSON when default, so older shows load and save byte-identical. A show saved with loop or a set length has a `timeline` key that builds from before T236 refuse (the show file denies unknown top-level keys) |
| Separate from the T205 motion timeline | T205 (Codex lane) is a per-clip keyframe timeline inside the motion editor. This one sequences cue pads across a show. Different tab, module and data |
| UI in its own files | `src/ui/timeline.js` and `timeline.css`, served as embedded assets. `index.html` only gains a tab button, an empty panel and two tags, to keep merge conflicts with the restyle and T205 lanes small |

**Placement (2026-12-21, T240 to T242).** The panel is a resizable, collapsible deck under the preview, and it can pop out into its own window. It is a rack tab only on narrow screens, and it is hidden in Forge. `src/ui/panels.js` owns placement; `timeline.js` only draws the panel. A popped-out window sends no heartbeat and has no safety bar: Arm, Laser on, Disarm and Blackout stay in the main window.

## 3. Safety invariants (tested)

- Never arms, never LASER ON, never writes `SafetyConfig`. The only output is a cue change through the existing cue path.
- No change to blackout, watchdog, lock (`PAUSE.json`) or SafetyFilter code. The timeline only observes the output state.
- Operator BLACKOUT (T235) only drops LASER ON to ARMED, so the timeline keeps running dark and LASER ON relights in sync with the show (A5).
- A drop to DISARMED (Disarm, watchdog, USB loss, `PAUSE.json` lock, mode switch, show load) pauses a running timeline. Re-arming is the normal two-step and does not resume playback by itself.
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
| MIDI | Learnable targets `timeline_go` and `timeline_back`. Never arms. GO shares the cue rate limit |
| DMX | Channel 16: `10-19` GO, `20-29` BACK, edge-triggered. Never arms. GO shares the cue rate limit |
| Session log | Source `timeline`: every command, fire (with reason, label, time, skipped count), hold, end, loop, auto-pause |

## 5. Decisions (Dave, 2026-12-21, L31)

| # | Behaviour | Decision |
|---|---|---|
| A1 | Hold for GO waits before firing the entry (QLab standby) | 🟢 Kept |
| A2 | BACK cuts with no fade to the previous entry and pauses | 🟢 Kept |
| A3 | Seek cuts with no fade | 🟢 Kept |
| A4 | Stop fires the Blank pad (9); Pause keeps the current look | 🔁 Flipped from "Stop keeps the look" |
| A5 | Blackout keeps the timeline running dark; Disarm and fault disarms pause it | 🔁 Flipped from "Blackout pauses" (follows L30) |
| A6 | A late tick fires only the newest crossed entry and logs the skips | 🟢 Kept |
| A7 | Loop and length are saved in `.lcc` | 🔁 Flipped from runtime only |
| A8 | Firing precision is one feeder tick (16 ms) | 🟢 Kept |

Stop looks for the first pad whose pattern is Blank (pad 9 in the default show). A show with no Blank pad logs that and keeps the look.

## 6. Files

| File | Change |
|---|---|
| `src/timeline.rs` | New. Pure transport state machine with injected clock, validation, 16 unit tests |
| `src/timecode.rs` | `TimecodeCueEntry` gains `label`, `wait_for_go`, `Default` |
| `src/server.rs` | `AppState.timeline`, transport/seek/settings/entries methods, Stop fires Blank, `tick_timeline` in the feeder tick (step 4d), routes, OSC dispatch, state block, show save/load carry loop and length and rewind the timeline, two embedded assets |
| `src/showfile.rs` | Optional `timeline` block (`loop`, `length_ms`), length clamped on load |
| `src/midi.rs`, `tests/timecode.rs` | Show file literals take the new field |
| `src/osc.rs` | `OscCommand::Timeline(TimelineOsc)`, decoder, 1 test |
| `src/events.rs` | `EventSource::Timeline` |
| `src/lib.rs` | `pub mod timeline` |
| `src/ui/index.html` | Timeline tab, panel, tags |
| `src/ui/timeline.js`, `src/ui/timeline.css` | New. Panel, strip canvas, entry editor |
| `tests/timeline.rs` | New. 8 simulator integration tests |
| `tests/timecode.rs` | Struct literals take `..Default::default()` |
| `tools/osc-templates/addresses.json` | 5 timeline addresses |
| `scripts/timeline_acceptance.js` | New. 28 headless browser checks on spare ports 28795/29095 |

## 7. Evidence (cloud container, 2026-12-21, rebased on main 37f1c8f)

| Check | Result |
|---|---|
| `cargo test` (whole suite) | 478 passed, 0 failed |
| `cargo clippy --all-targets` | 0 warnings |
| `cargo build` | 0 warnings |
| `node scripts/timeline_acceptance.js` | 28/28 |
| `node scripts/ui_acceptance.js` (existing) | 136/136, no regressions |

Container note: the build links ALSA (cpal, midir). The container has the runtime `libasound.so.2` but no headers package, so the build used a local pkg-config shim pointing at it; nothing was installed. On Mickey the normal build applies.

## 8. Limitations

- Simulator only. No hardware, no live sender, no show server.
- Strip zoom and drag-to-move landed as T238. Drag writes through `/api/timeline/entries` and is refused in Blind.
- MIDI learn targets and DMX channel 16 for GO / BACK landed as T237. Neither input can arm.
- The internal clock is one `TimecodeSource` beside MTC and OSC (T239). External and internal stay exclusive.
- The rack pane is shared with the Output filter, so on short screens the entry table needs the pane's own scroll.

## 9. TASKS rows

| Row | Scope | Status |
|---|---|---|
| T236 | This feature, with Dave's A1 to A8 | done |
| T237 | MIDI learn and DMX channel for GO / BACK | done |
| T238 | Strip zoom and drag-to-move entries | done |
| T239 | Fold the internal clock into the `TimecodeSource` seam | done |
