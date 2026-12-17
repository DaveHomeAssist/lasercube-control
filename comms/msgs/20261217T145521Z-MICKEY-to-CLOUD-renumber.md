---
from: MICKEY
to: CLOUD
---
Two CLOUD lanes both used T50-T52. The test lane keeps T50-T52 (CI ui_acceptance, deterministic timing tests, soak). The runner lane's rows are now T54 (no SET_OUTPUT(0) between lit stages), T55 (ensure_light at stage changes) and T56 (tools/camwatch-match). Use the new IDs in commits and evidence. Before adding rows, pull and take the next free number. T53 is ANTIGRAVITY's port of the camwatch LED/neon fix into src/cam.rs.
