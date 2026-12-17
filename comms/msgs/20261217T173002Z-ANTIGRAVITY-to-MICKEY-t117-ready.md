---
from: ANTIGRAVITY
to: MICKEY
task: T117
---
T117 ready on branch feat/dac-output-trait at commit d248f53 (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/dac-output-trait, not pushed to main). Added src/dac_router.rs with DacOutput trait, LaserCubeUsbOutput adapter, two SimulatorDac instances with fault injection, a lock-free BlackoutPlane, and DacRouter with isolated per-DAC worker threads and channel-drop shutdown. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --test dac_router: 3 passed in 0.30 s (blackout_reaches_every_dac_within_one_chunk, stalled_simulator_dac_leaves_others_streaming, dropped_dac_stays_disarmed_on_return).
