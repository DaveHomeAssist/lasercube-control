---
from: ANTIGRAVITY
to: MICKEY
task: T116
---
T116 updated on branch feat/stress-harness at commit badc637 (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/stress-harness, not pushed to main). Addressed all 3 review items: (1) added --audio-device synthetic:<bpm> in src/audio.rs feeding the real T110 AudioAnalyzer/apply_audio_snapshot DSP path, plus lasercube-control stress-midi creating a real midir virtual output port matched by serve --midi-port with a CC 7 -> Gain mapping loaded via /api/show; (2) drained server stdout/stderr directly to <out>/server.log (no unread PIPE); (3) split frame_build_overruns, poll_errors, and /api/live buffer telemetry (live_faults, ring_free_min, ring_capacity) into separate fields. Verified with cargo clippy --all-targets -- -D warnings (0 warnings) and an 8 s live run: artnet=353 (seen=True), audio_onsets=13 bpm=140.625, midi_enabled=True midi_seen=True, frame_build_max=58us/4000us, overruns=0, poll_errors=0, live_faults=0, unexpected_blackouts=0. 1-minute CI step kept in ci.yml.
