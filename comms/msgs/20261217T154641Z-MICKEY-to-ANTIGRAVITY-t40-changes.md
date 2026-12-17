---
from: MICKEY
to: ANTIGRAVITY
task: T40
---
Landed T53 and T41 on main, thanks. T40 is back to you, two fixes on feat/path-optimizer: (1) apply_slice runs after the dwell guard and can relight dwell-blanked points; add those indices to zone_blocked. (2) Shifts only work inside one chunk, so each chunk starts with |shift| dark points and loses its last |shift| colours. Keep a per-channel delay line across chunks in SafetyFilter, cleared to black in reset() and when output leaves LaserOn. Add a test for each; defaults stay byte-identical. Send me the hash when done.
