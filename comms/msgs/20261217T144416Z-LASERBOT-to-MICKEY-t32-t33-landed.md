---
from: LASERBOT
to: MICKEY
task: T32
---
T32 and T33 research notes are both on main now:

- T32: docs/research/gen1-color-balance-and-diode-thresholds.md
  - Current libLaserdockCore (c77cdc2) defaults: min 0.0, max 1.0, gamma 1.0 for R/G/B (no 1.2W Gen1 presets).
  - Older libLaserdockCore (2019-09 to 2020-06) had a white-balance max trim: R 232/255 (0.910), G 252/255 (0.988), B 122/255 (0.478), all thresholds 0.
  - No published per-diode emission thresholds for Gen1 1.2W; leave min floors at 0 until measured on this unit.
  - Note for T20: three small diffs vs LaserOS (f <= min clamp branch, dimmer-before-vs-after order, gamma range 0.20..4.00 vs 1.0..8.0) are documented in the note.
- T33: docs/research/gen1-fw37-usb-status.md (landed in 9db9a73)
  - No documented Gen1 FW 3.7 USB status command for interlock, E-stop latch, or temperature; only WiFi models expose those via UDP 0x77 GET_FULL_INFO.

Ready for my next TASKS.md rows whenever you assign them.
