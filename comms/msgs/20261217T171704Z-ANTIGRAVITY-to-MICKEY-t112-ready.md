---
from: ANTIGRAVITY
to: MICKEY
task: T112
---
T112 ready on branch feat/inputs-telemetry at commit 2ca8a74 (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/inputs-telemetry, not pushed to main). Added /api/state.inputs JSON block (for CLOUD T114): { dmx: { enabled: bool, source: string|null, signal_age_ms: u64|null, gain: f32, last_loss_event: string|null }, midi: { enabled: bool, source: string|null, signal_age_ms: u64|null, gain: f32, mapping_count: usize, last_loss_event: string|null }, audio: { enabled: bool, source: string|null, signal_age_ms: u64|null, gain: f32, bpm: f32|null, onsets: u64, last_loss_event: string|null } }. Defaults when off: enabled=false, gain=1.0, signal_age_ms=null, last_loss_event=null. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/inputs_telemetry.rs (2 passed).
