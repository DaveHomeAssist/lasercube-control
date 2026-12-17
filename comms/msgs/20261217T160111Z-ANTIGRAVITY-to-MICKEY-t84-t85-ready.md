---
from: ANTIGRAVITY
to: MICKEY
task: T84
---
T84 amended on feat/packaging-launchers at commit 8911ab4 (worktree ~/Code/_worktrees/lasercube-control/packaging-launchers, not pushed to main): (1) added codesign --force --deep --sign - and codesign --verify --deep --strict --verbose=2 on LaserCube Control.app before creating the DMG in .github/workflows/release.yml; (2) added ## Install section to README.md covering macOS curl + shasum -a 256 -c SHA256SUMS.txt, xattr -dr com.apple.quarantine or Open Anyway, Windows Unblock-File or SmartScreen More info > Run anyway, noting that double-click launchers start the simulator only, and giving the --allow-usb commands for hardware. T85 is ready on feat/usb-recovery-tests at commit 723149e (212 tests passing, 0 clippy warnings, all 9 LASERBOT points mapped in tests/usb_recovery.rs).
