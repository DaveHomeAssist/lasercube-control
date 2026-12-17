# Research: dark output and the US E-stop latch

Date: 2026-12-17. Hardware: LaserCube 1.2W Gen 1 USB, firmware 3.7, US unit with E-stop box.

## Outcome

On 2026-12-17 every run from 13:20 to 13:59 UTC was dark. The cause was the US E-stop box's latch, not the USB stream. At 14:10 UTC Nick pressed the green RESET button, and the same server lit the cube at 30%, 50% and 100%. Until the button is pressed, the cube reads `0x81 = 1` and drains its ring at full rate with the diodes off. That is why software telemetry looked normal.

## Ruled out

| Hypothesis | Evidence | Status |
|---|---|---|
| LaserOS "Device Authentication" gates output | In libLaserdockCore (Wicked, GPLv3), the host sends `0xB0` plus a challenge and checks the `0xB1` reply (a SHA204 chip on the cube). Over USB the result is never sent back to the cube. Liberation's open backend (libera-laser) never sends it. | Ruled out |
| Enable order (SET_OUTPUT(1) mid-stream) | Tested on Nick's PC 13:5x UTC with three orders (Wicked, libLaserdockCore, ours): all dark until the green button | Ruled out |
| Runner-mode (`0xC0`) leftovers | Same tests, toggle on and off | Ruled out |
| Sample layout, rate, driver | Identical 8-byte LE layout in laserdocklib, libLaserdockCore, libera-laser, laserdock_python and laser-dac-rs; 25 kpps under the max of 64000; libusbK is what Wicked's FAQ prescribes | Ruled out |
| Extra endpoints | LaserOS's core claims only interfaces 0 and 1 (alt 1) and never uses iso `0x04` or interface 2 | Ruled out |

## What re-latches the E-stop

| Trigger | Source | Status |
|---|---|---|
| Main power loss | 21 CFR 1040.10(f)(10) (Class IV manual reset after a power loss over 5 s); LaserCube US manual p. 5 | Documented |
| Remote interlock cycled (STOP pressed, E-stop cable or key off) | 21 CFR 1040.10(f)(10); US manual p. 5 and p. 14 | Documented |
| USB unplug | US manual p. 5 says only that the laser turns off | Unknown: T6 tests it |
| `SET_OUTPUT(0)` (disarm, blackout, session end) | Not named by any source; the rule does not require it | Unknown: T6 tests it |
| Idle or ring underrun | Not named by any source | Unknown: T6 tests it |

Reset procedure (US manual p. 14): once the E-stop's white light flashes twice, press green RESET once (single press and release). Rapid or held presses stop it working.

## Reading the latch

No public USB command reports it. `0x81` is only the software output flag. Network cubes report an interlock flag in `GET_FULL_INFO` (`0x77`), flags byte 5, bit 1 on firmware 0.13 or newer (libLaserdockCore `LaserDockNetworkDevice.cpp`, laser-dac-rs `lasercube_network/status.rs`). Nothing shows that it works over USB, and we do not probe it. The console relies on camera evidence instead: `latched` in `/api/live` (see `docs/LIVE_MONITOR.md`). Without a camera, it asks for a manual check at ARM.

## Other software that drives a USB LaserCube

| Software | USB Gen 1 | Relationship | Notes |
|---|---|---|---|
| LaserOS | Yes | First-party | Host-side genuineness check |
| Liberation | Yes | Listed by Wicked; new cubes ship with 3 months free | Open backend libera-laser, no auth |
| LaserShowGen | Yes | Listed by Wicked | Free tier |
| Millumin | Yes | Listed by Wicked | Paid |
| Modulaser | Yes (older USB units) | Listed by Wicked; same authors as laser-dac-rs | Trial |
| MadMapper + MadLaser | Mac only over USB | Listed by Wicked | Not usable on Nick's Windows PC |
| QuickShow, BEYOND, TouchDesigner | No | Ultra MK2 and Pro only | |

No licensed SDK or partner-only key was found.

## Sources

- laser-dac-rs: https://github.com/ModulaserApp/laser-dac-rs
- Wicked laserdocklib (archived): https://github.com/Wickedlasers/laserdocklib
- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore
- libera-laser (Liberation backend): https://github.com/sebleedelisle/libera-laser
- laserdock_python: https://github.com/dlernstrom/laserdock_python
- LaserCube US Owner's Manual: https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf
- 21 CFR 1040.10: https://www.law.cornell.edu/cfr/text/21/1040.10
- LaserOS compatible apps: https://www.laseros.com/compatible-apps/
- LaserOS FAQ: https://www.laseros.com/faq/
- LaserOS common mistakes: https://www.laseros.com/blog/common-lasercube-mistakes/
- US vs international LaserCube: https://phantomdynamics.com/blog/what-are-the-differences-between-the-laser-cube-usa-version-and-the-international-version/
- xlaser LaserCube FAQ: https://www.xlaser.com/pages/lasercube-faq
