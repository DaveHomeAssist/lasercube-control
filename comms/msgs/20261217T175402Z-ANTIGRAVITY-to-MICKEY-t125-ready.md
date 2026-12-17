---
from: ANTIGRAVITY
to: MICKEY
task: T125
---
T125 ready on branch feat/cue-crossfade at commit 4ae44fd (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/cue-crossfade, not pushed to main). Added src/crossfade.rs (ActiveCrossfade + point-wise blend_frames preserving blanking, never exceeding max(a, b) in any channel/intensity, monotonically darkening fades into Blank), wired into AppState::trigger_cue_with_fade, POST /api/cue (optional fade_ms), apply_timecode_actions (crossfade_ms), and AppState::current_raw_frame (before SafetyFilter::apply so keep-out masks and dimmer always apply mid-fade). Blackout clears any active crossfade. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/crossfade.rs (3 passed: one_second_crossfade_at_25kpps_never_exceeds_max_of_either_cue, fade_into_blank_darkens_monotonically, keep_out_mask_blanks_points_mid_fade) + tests/timecode.rs (4 passed).
