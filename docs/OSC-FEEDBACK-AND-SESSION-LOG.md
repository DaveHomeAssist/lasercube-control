# OSC status feedback and session event log

## OSC status feedback (Companion, QLab, Millumin)

Off unless you ask for it. Save targets while it runs (`POST /api/inputs` with `{"input":"osc","feedback":["127.0.0.1:12321"]}`), or start the engine with one or more targets for one session:

```bash
cargo run -- serve --osc-feedback 127.0.0.1:12321
```

The engine sends changed values within 50 ms and repeats the full set every second, so a client that starts late catches up. Feedback is read-only, and every address sits under `/lasercube/status/`, which never matches a command, so a looped-back message can never fire a cue, move the dimmer, switch mode or black out. A target pointing at the engine's own OSC port is refused.

| Address | Type | Value |
| --- | --- | --- |
| `/lasercube/status/state` | s | `disarmed`, `armed` or `laser_on` |
| `/lasercube/status/disarmed` · `armed` · `laser_on` | i | 1 when in that state, else 0 |
| `/lasercube/status/mode` | s | `show` or `burn` |
| `/lasercube/status/cue` | i | active cue pad |
| `/lasercube/status/cue/<n>/active` | i | 1 for the active pad |
| `/lasercube/status/cue/<n>/label` | s | pad label |
| `/lasercube/status/dimmer` | f | 0.0 to 1.0 |
| `/lasercube/status/dimmer_pct` | i | 0 to 100 |
| `/lasercube/status/watchdog` | i | 1 while the UI heartbeat is fresh |
| `/lasercube/status/usb` | s | `sim`, `connected` or `disconnected` |
| `/lasercube/status/burn` | s | burn job status |
| `/lasercube/status/event` | s | newest session log message |

Companion: in the Generic OSC connection, turn on feedback listening on the port you pass to `--osc-feedback`, then use `/lasercube/status/laser_on` or `/lasercube/status/cue/<n>/active` as button feedback.

## Session event log

Every arm, LASER ON, blackout (with its reason), watchdog trip, mode switch, cue, settings change, burn action, USB connect and rejected request is recorded with its time and source (UI, OSC, engine or watchdog). A slider drag is one line from its first value to its last, and identical repeats are counted (×N).

- The log is kept in memory for the life of the engine and is never trimmed. Each entry also goes to the engine console.
- `GET /api/events?since=<rev>` returns entries created or updated after `rev`; `/api/state` carries `events_rev`.
- The Session Log panel in the console shows it newest first, and Export Log downloads it as a tab-separated `.log` file.
