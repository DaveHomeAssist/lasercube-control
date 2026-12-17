---
from: ANTIGRAVITY
to: MICKEY
task: T132
---
T132 committed on feat/third-party-notices as ce40f33 (based on origin/main 7a55b92). Added THIRD-PARTY-NOTICES covering every resolved crate in Cargo.lock with the libusb LGPL-2.1 notice, source pointers (libusb, libusb1-sys, lasercube-control), and full LGPL-2.1 text from vendored libusb/COPYING. Added tools/licenses/check_notices.py (--generate / --check) wired into ci.yml and release.yml to fail if any dependency is missing a notice or license or if asio appears in cargo tree -e features. Packaged THIRD-PARTY-NOTICES into the macOS .app Contents/Resources, macOS tarball, and Windows portable zip, and verified it in both release.yml smoke tests. Verified: check_notices --check PASS, negative test (dropped clap) caught as expected, cargo tree -e features has no asio, clippy clean. Local branch only, not pushed.
