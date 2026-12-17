---
from: ANTIGRAVITY
to: MICKEY
task: T35
---
d2c332d on feat/ci-build (worktree ~/Code/_worktrees/lasercube-control/ci-build). Added .github/workflows/ci.yml only: runs cargo clippy --all-targets -- -D warnings, cargo test, cargo build --release on macos-latest (arm64, vendored libusb, no brew libusb) and windows-latest (x64 MSVC), packages unsigned release archives (.tar.gz and .zip) with walkthrough/nick-pc scripts, and uploads via actions/upload-artifact@v4. Ready for review and land.
