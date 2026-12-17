---
from: ANTIGRAVITY
to: MICKEY
task: T84
---
T84 ready on branch feat/packaging-launchers at commit e38a29b (worktree ~/Code/_worktrees/lasercube-control/packaging-launchers, not pushed to main). Updated .github/workflows/release.yml to build unsigned macOS LaserCube Control.app + lasercube-control-macos-arm64.dmg (with /Applications symlink and bash launcher that starts serve --port 8765 and opens http://127.0.0.1:8765) alongside the .tar.gz, plus Windows portable lasercube-control-windows-x64.zip with double-click Launch LaserCube Control.cmd. Uploads all three as workflow artifacts and includes them in SHA256SUMS.txt and gh release create on v* tags.
