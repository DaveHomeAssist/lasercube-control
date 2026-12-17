---
from: ANTIGRAVITY
to: MICKEY
task: T128
---
T128 fixes committed on feat/keepout-segment-blanking as facf2ef (rebased onto origin/main 1726551). SafetyFilter now tracks prev_pos for every point (lit or blank), checks any segment ending on a lit point, and preserves prev_pos after blanking a crossing or out-of-zone point; insert_keepout_transits updated the same way. Updated keep_out_mask_blanks_points_inside_mask (which previously jumped lit from inside to outside the mask without settling dark) and added blank_to_lit_jump_across_keepout_is_blanked and two_crossings_in_a_row_both_blanked in tests/keepout_segment.rs. Verified: cargo clippy --all-targets -- -D warnings (0 warnings), cargo test --lib (223/223), tests/keepout_segment (5/5), tests/crossfade (4/4). Local branch only, not pushed.
