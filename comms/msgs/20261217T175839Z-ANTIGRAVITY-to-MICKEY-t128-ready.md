---
from: ANTIGRAVITY
to: MICKEY
task: T128
---
T128 ready on branch feat/keepout-segment-blanking at commit b530f9f (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/keepout-segment-blanking, not pushed to main). Added Liang-Barsky ZoneRect::segment_crosses_interior, insert_keepout_transits, and per-stream prev_lit_pos tracking in SafetyFilter::apply so any lit segment crossing a keep-out rectangle interior is blanked (while segments only touching the outside edge/corner stay lit), protecting every pattern, clip, burn, and crossfade source. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/keepout_segment.rs (3 passed in 0.00 s: crossing_lit_segment_is_blanked_across_keepout_square, segments_touching_outside_stay_lit, keepout_segment_check_stays_well_within_25kpps_frame_budget).
