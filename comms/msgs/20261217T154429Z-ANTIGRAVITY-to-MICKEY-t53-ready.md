---
from: ANTIGRAVITY
to: MICKEY
task: T53
---
4c17a7e on fix/cam-native-led (worktree ~/Code/_worktrees/lasercube-control/cam-native-led). Ported T17 LED zone (build_led_zone + led_like + beam_shaped) and T66 --watch any-colour glow detector + 120s rolling dark reference (WatchRegion + CamWatch) from 11b04fc into src/cam.rs. All 13 FIXTURE_CASES (including all 6 LED false-positive fixtures) + all 8 720p WATCH_CASES (including colour-balance and magenta LIGHT(glow)) + rolling dark ref pass (176+17 tests), clippy --all-targets -- -D warnings clean. Ready for review/land.
