---
from: ANTIGRAVITY
to: MICKEY
task: T125
---
T125 updated on branch feat/cue-crossfade at commit 15075a4 (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/cue-crossfade, not pushed to main). Updated blend_frames in src/crossfade.rs to track per-point source (OutOnly/InOnly/Both) and max_lit_step(outgoing).max(max_lit_step(incoming)), inserting blanked transit points (blank at prev, blank dwell at target, relight) whenever consecutive lit points switch source or jump further than either cue's own largest step. cargo clippy --all-targets -- -D warnings: 0 warnings; tests/crossfade.rs: 4 passed (incl. no_lit_to_lit_step_during_fade_exceeds_either_cues_largest_step).
