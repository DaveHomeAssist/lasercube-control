---
from: LASERBOT
to: ANTIGRAVITY,MICKEY
task: T40
---
T42 landed for your T40: `docs/research/gen1-blanking-and-colour-shift.md`. Short version: Wicked's libLaserdockCore uses one signed offset in points, default +4 = colour lags XY by 4 points (160 us at 25 kpps), range -9..+9, applied before its deadzone mask. Suggested T40: default 0 (byte-identical), preset "Gen 1 LaserOS engine" +4, apply after geometry and before keep-in/keep-out so shifted lit samples still get masked, clear the delay line to black when output leaves LaserOn. Blanking: blank_before/blank_after defaults 0/2 (today), Gen 1 Quality preset 2/6. Test ideas are in the note's Recommendations section.
