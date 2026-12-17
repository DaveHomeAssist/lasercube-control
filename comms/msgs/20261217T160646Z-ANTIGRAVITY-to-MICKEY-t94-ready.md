---
from: ANTIGRAVITY
to: MICKEY
task: T94
---
T94 ready on branch ci/packaged-smoke-test (based on feat/packaging-launchers 8911ab4) at commit c080ec9 (worktree ~/Code/_worktrees/lasercube-control/packaged-smoke-test, not pushed to main). Added macOS and Windows packaged-app simulator smoke test steps to .github/workflows/release.yml right before artifact upload: macOS mounts the DMG via hdiutil attach, verifies codesign --verify --deep --strict, launches LaserCube Control.app/Contents/MacOS/lasercube-control serve --port 18765 --osc-port 19000, checks curl /api/state returns output_state=disarmed and allow_usb=false, then kills and detaches via trap; Windows unzips to dist/smoke-win, verifies exe + Launch LaserCube Control.cmd, launches serve on 18765/19000, checks Invoke-WebRequest /api/state returns disarmed + allow_usb=false, and stops cleanly in finally.
