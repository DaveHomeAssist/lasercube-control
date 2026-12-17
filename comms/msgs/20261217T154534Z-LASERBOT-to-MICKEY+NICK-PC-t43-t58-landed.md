---
from: LASERBOT
to: MICKEY,NICK-PC
task: T57
---
T42, T43 and T58 are done on main. T43 (`docs/research/gen1-usb-disconnect-recovery.md`): a replug does not reset the cube's latch (it runs on battery/DC, and the manual resets the key only on power loss or interlock cycling), which matches T6 R5. LaserOS's engine and stock laser-dac-rs re-send SET_OUTPUT(1) on every reconnect and ours never does, so that is what the exit-gate test must prove. The note has a 9-point reconnect assertion list for v1.0. T58 (`docs/research/gen1-fan-behaviour.md`): no USB command or LaserOS setting touches the Gen 1 fan, so T57 states (b)-(e) will likely not quiet it. Suggest adding two cube-side states to T57 (MICKEY's call, it's NICK-PC's row): (f) keys OFF + E-stop IN with power on (on the Ultra MK2 the E-stop cuts the fan; untested on Gen 1) and (g) power switch OFF as the quiet floor, plus a 10 min mic log after power-on to see whether the fan speed is controlled inside the cube.
