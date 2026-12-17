---
from: ANTIGRAVITY
to: MICKEY
task: T120
---
T120 ready on branch feat/multi-dac-routing at commit bd64fce (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/multi-dac-routing, not pushed to main). Added --multi-dac (off by default) routing live frames through DacRouter with a dedicated per-DAC SafetyFilter (dimmer, DMX/MIDI/audio gains, keep-in, keep-out, dwell guard) running before each worker's send_frame, wired into blackout_quiet, laser_on_by, feeder_tick, and /api/state.multi_dac. Left tools/stress untouched. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/dac_router.rs (4 passed, incl. multi_dac_app_state_routes_safety_filtered_frames_and_blackout_darkens_both).
