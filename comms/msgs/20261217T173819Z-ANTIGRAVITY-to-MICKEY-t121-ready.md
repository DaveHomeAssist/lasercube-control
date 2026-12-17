---
from: ANTIGRAVITY
to: MICKEY
task: T121
---
T121 ready on branch feat/timecode-cuestack at commit 4246ed7 (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/timecode-cuestack, not pushed to main). Added src/timecode.rs with MTC (Quarter-Frame 0xF1 + Full-Frame SysEx) and OSC /lasercube/timecode (SMPTE string + float seconds) decoders, off by default, driving TimecodeCueEntry lists with per-cue start_ms and crossfade_ms via trigger_cue_by(EventSource::Timecode, ...). Lost timecode (> 1 s) holds the current cue and logs a one-shot timecode loss event; never arms, never writes SafetyConfig. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/timecode.rs (3 passed: mtc_30fps_stream_fires_cues_within_one_frame, osc_timecode_fires_cues_and_never_arms, lost_timecode_holds_current_cue_and_logs_it).
