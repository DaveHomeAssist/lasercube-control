# Gate 2B Hardware Findings (Nick's PC, 2026-12-17 UTC)

Host: `DESKTOP-OAURU90` (Nick's Windows PC)
Unit: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`LC207200086`, USB serial `431FD0D000000335`, FW `3.7`)
Baseline `main`: `772e757`
Status: Hardware emission proven via LaserOS (`11:42` and `12:54 UTC`); black-samples bug fixed (`65f99b6`); `10%` live test at `~13:20 UTC` showed no light (leading hypothesis: diode lasing threshold at byte `26/255`); `30%` (byte `77`) and `50%` (byte `128`) repeats running on Nick's PC (result pending)

## Verified Findings (2026-12-17 UTC)

1. **Hardware proven healthy via LaserOS `0.18.6`:**
   - Installed LaserOS `0.18.6` on Nick's PC.
   - `11:38 UTC`: LaserOS detected and connected to the LaserCube over USB.
   - `11:42 UTC` and `12:54 UTC` (wall cam): LaserCube lased cleanly under LaserOS. Hardware, optics, keys, interlock, and E-stop are working normally.

2. **Server-to-USB fixes & diagnostics landed on `main` (through `772e757`):**
   - **`65f99b6` (black-samples fix):** Root cause was sending an empty `Frame` on connect/disarm/idle; `laser-dac 0.14.2` never promotes a pending frame past an empty one (`presentation/engine.rs:147-150`), leaving all USB samples black. Fixed by sending `blank_frame()`.
   - **`feba10f`:** Live monitor endpoint `GET /api/live` (`src/live.rs`, `docs/LIVE_MONITOR.md`).
   - **`30a006c`:** `tools/nick-pc/nick-gate.ps1` snooze pop-up for Nick.
   - **`62f9a39`:** Dimmer-stall fix (output filter never waits on the config lock).
   - **`772e757`:** `tools/camwatch` beam detector (`camwatch.py` + fixtures).

3. **Live hardware test (`~13:20 UTC`) & diode threshold hypothesis:**
   - Our software ran on Nick's PC (server on `:8766`, USB) at `10%` dimmer at `~13:20 UTC`, and Nick saw no light.
   - **Leading hypothesis:** Diode lasing threshold. Because dimmer scales color linearly in `laser-dac`, `10%` sends green byte `26/255`, which is likely below the diode's lasing threshold.
   - **In progress:** `30%` (byte `77`) and `50%` (byte `128`) repeats were running on Nick's PC; result pending.

4. **Wall-cam green glare is not the laser beam:**
   - A steady green glare visible on Nick's wall camera remained identical from `11:42` to `11:58 UTC` across LaserOS open, LaserOS closed, and our output off.
   - Treated as non-beam light (likely an indicator LED near the lens), not stray emission.

5. **Remote access note:**
   - RustDesk was installed as a Windows service on Nick's PC earlier on `2026-12-17` (remote session now runs elevated).
