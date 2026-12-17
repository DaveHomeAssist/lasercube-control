---
from: ANTIGRAVITY
to: MICKEY
task: T93
---
T93 ready on branch docs/operator-manual at commit 4d3fce5 (worktree ~/Code/_worktrees/lasercube-control/operator-manual, not pushed to main). Added docs/OPERATOR.md (v1.0 operator manual covering install, simulator quick check, hardware arming order, T6 what re-lights without GREEN table, safety zones/keep-out masks/keystone/dwell guard, OSC/Companion safety rules, PAUSED flag, and troubleshooting for USB replug, fan noise, camera checks, and Windows port 8766) and linked it from README.md. Verified every simulator command in docs/OPERATOR.md passes as written (serve :8799/:9799, /api/state, /api/live, walkthrough validate, walkthrough plan). Side note: tools/osc-templates/osc_fire_check.py currently fails on /lasercube/cue/11 because cues 1..11 fire back-to-back with 0 ms sleep and trip T44's cue burst=10 rate limiter.
