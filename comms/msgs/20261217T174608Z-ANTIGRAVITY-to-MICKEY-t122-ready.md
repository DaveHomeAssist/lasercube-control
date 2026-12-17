---
from: ANTIGRAVITY
to: MICKEY
task: T122
---
T122 ready on branch feat/timecode-server-wire at commit 4004acd (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/timecode-server-wire, not pushed to main). Wired TimecodeEngine into server behind --timecode mtc|osc and --timecode-port <NAME> (off by default), added /api/state.inputs.timecode ({ enabled, source, signal_age_ms, timecode, active_cue_id, cue_count, lost, last_loss_event }), added ShowFile::timecode_cues persistence in .lcc show files, and wired MTC midir listener + OSC /lasercube/timecode + feeder_tick loss check. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/timecode.rs (4 passed, incl. mtc_virtual_midir_port_fires_show_cues_and_loss_holds_cue) + tests/inputs_telemetry.rs (2 passed).
