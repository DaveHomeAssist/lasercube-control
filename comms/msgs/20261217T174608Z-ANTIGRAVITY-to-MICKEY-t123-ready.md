---
from: ANTIGRAVITY
to: MICKEY
task: T123
---
T123 ready on branch feat/usb-behind-dac-router at commit e737d99 (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/usb-behind-dac-router, not pushed to main). Moved the live USB LaserCube behind DacRouter (via SharedLaserCubeUsbOutput wrapping Arc<Mutex<UsbOutputManager>>) when --multi-dac is enabled, leaving the single-DAC path completely untouched when off. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/usb_recovery.rs (10 passed, incl. t123_multi_dac_usb_recovery_and_byte_identical_samples proving byte-identical fake transport samples and single SET_OUTPUT(1) with and without --multi-dac) + tests/dac_router.rs (4 passed).
