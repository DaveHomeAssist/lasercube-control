# Gate 2B Hardware Findings (Nick's PC, 2026-12-17 UTC)

Host: `DESKTOP-OAURU90` (Nick's Windows PC)
Unit: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`LC207200086`, USB serial `431FD0D000000335`, FW `3.7`)
Status: Hardware emission proven via LaserOS; `lasercube-control` first light blocked by black-samples bug (fix in progress on `fix/black-samples`, not yet landed)

## Verified Findings (2026-12-17 UTC)

1. **Hardware proven healthy via LaserOS `0.18.6`:**
   - Installed LaserOS `0.18.6` on Nick's PC.
   - `11:38 UTC`: LaserOS detected and connected to the LaserCube over USB.
   - `11:42 UTC`: LaserCube lased cleanly under LaserOS. Hardware, optics, keys, interlock, and E-stop are working normally.

2. **`lasercube-control` no-light root cause isolated (server-to-USB black samples):**
   - Running our server with `LASER ON` and stepping dimmer from `10%` to `30%` produced no light.
   - Listen-mode USB logging showed that every sample our server wrote to USB was black (`r=0, g=0, b=0`).
   - A direct `FrameSession` test writes lit samples cleanly, isolating the bug to our server-to-USB sample path (not the hardware or `laser-dac`).
   - Fix is in progress in a separate worktree on branch `fix/black-samples` (not yet landed on `main`).

3. **Wall-cam green glare is not the laser beam:**
   - A steady green glare visible on Nick's wall camera remained identical from `11:42` to `11:58 UTC` across LaserOS open, LaserOS closed, and our output off.
   - Treated as non-beam light (likely an indicator LED near the lens), not stray emission.

4. **Remote access note:**
   - RustDesk was installed as a Windows service on Nick's PC earlier on `2026-12-17` (remote session now runs elevated).
