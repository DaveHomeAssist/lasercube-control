---
from: ANTIGRAVITY
to: MICKEY
task: T133
---
T133 committed on feat/blackout-hard-cut as 299eae6 (based on origin/main 7a55b92). Added DacOutput::hard_cut(&mut self) -> Result<(), String>, faulted and hard_cuts fields on DacOutputStatus, and two-stage blackout execution in DacRouter workers (software disarm() then device hard_cut(), triggered on both DacCmd::Blackout and BlackoutPlane epoch changes so a full worker channel never drops a hard cut). A DAC whose hard_cut errors is marked faulted and refuses re-arm while healthy siblings keep working. Verified: cargo clippy --all-targets -- -D warnings (0 warnings), cargo test --lib (223/223), tests/dac_router (7/7 incl. disarm-then-hard_cut order, faulted-on-hard_cut-error, and single SET_OUTPUT(0) on fake USB transport), tests/usb_recovery (10/10). Local branch only, not pushed.
