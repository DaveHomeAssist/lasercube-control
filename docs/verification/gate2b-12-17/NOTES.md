# Gate 2B Hardware Findings (Nick's PC, 2026-12-17 UTC)

Host: `DESKTOP-OAURU90` (Nick's Windows PC)
Unit: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`LC207200086`, USB serial `431FD0D000000335`, FW `3.7`)
Baseline `main`: `1d153e0`
Status: **🟢 FIRST LIGHT PASSED with our software at `14:10 UTC`** (confirmed by Dave). Every earlier dark run was caused by the unpressed green arm button on Nick's E-stop box, not by software; those results are invalid.

## RESULT: First light PASSED (2026-12-17 14:10 UTC)

- **Setup:** `lasercube-control` server on Nick's PC (`DESKTOP-OAURU90`), port `:8766`, USB, LaserCube 1.2W Gen 1, firmware `3.7`. Keys ON, E-stop OUT, **green arm button pressed (twice)**.
- **Run (white test grid):**

  | UTC | Step | Peak byte |
  | --- | --- | --- |
  | `14:10:02` | 30% | `77` |
  | `14:10:08` | 50% | `128` |
  | `14:10:13` | 100% | `255` |
  | `14:10:18` | Blackout | `0` |

- **Live monitor (`GET /api/live`):** verdict "Sending light, cube consuming", ~25 kpps, ~80% of samples lit.
- **Human confirmation:** Dave confirmed light ("YES", `14:10:52 UTC`).

## Root cause of the dark runs: the green arm button (physical)

- Nick's E-stop box has a **GREEN arm button that must be pressed (twice) after keys ON and E-stop OUT**. Until it is pressed, the cube does not emit, whatever the software sends.
- No pop-up, checklist or run asked for it, so these results are **invalid** (taken with the arming chain incomplete): `13:20` (10%), `13:41` (50/75/100%), `13:45` (LaserOS handover), `13:58` (enable-order probes).
- Nick had been saying it for hours.
- **Red herrings, retired:** the "Wicked Lasers restricted handshake (`0xB0`/`0xB1`)" theory and the diode-threshold theory in finding 3 below. No support email was sent.
- **Fix in process:** Nick's PC session is adding the green-button step to every pre-fire checklist in `tools/nick-pc`. Pre-fire order: keys ON → E-stop OUT → interlock seated → green button ×2 → arm in software.
- **Lessons:** Believe Nick about his own hardware. Check the physical arming chain (keys, E-stop, green button, interlock) before software theories.

## Next steps (after first light)

1. Brightness sweep down to 10% with `tools/sweep/threshold_sweep.py` on Nick's PC (green button first). Whether 10% (byte `26`) is visible is an open measurement, not a known failure.
2. Test the E-stop with light on, then finish Gate 2 Checklist B.
3. Antigravity: LaserOS-style Color Balance (per-channel min/max/gamma, `feat/color-balance`), defaults byte-identical. First cut on `main` as `8d9c86a` (14:14 UTC); not yet checked on hardware.
4. Recommended: SSH over Tailscale to Nick's PC (key auth, tunnel to keep the localhost-only USB rule); a fixed camera aimed at a target in the beam path with the `camwatch` verdict fed into `/api/live`; a `STATUS.md`/`TASKS.md` so agents stop stalling; Antigravity auto-allow for `git`/`cargo` (Dave's setting); the green button in every pre-fire step.

## Verified Findings (2026-12-17 UTC, earlier in the day)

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
   - **`9b2e72d`:** Gate 2B docs (this file's first version).
   - **`1d153e0`:** `tools/sweep/threshold_sweep.py` stdlib HTTP brightness sweep.

3. **SUPERSEDED (14:10 UTC): this run was invalid because the green arm button had not been pressed; the threshold hypothesis below is retired.** Live hardware test (`~13:20 UTC`) & diode threshold hypothesis:
   - Our software ran on Nick's PC (server on `:8766`, USB) at `10%` dimmer at `~13:20 UTC`, and Nick saw no light.
   - **Leading hypothesis:** Diode lasing threshold. Because dimmer scales color linearly in `laser-dac`, `10%` sends green byte `26/255`, which is likely below the diode's lasing threshold.
   - **Resolved at `14:10 UTC`:** with the green button pressed, 30% (byte `77`), 50% (`128`) and 100% (`255`) all lit (see RESULT above).

4. **Wall-cam green glare is not the laser beam:**
   - A steady green glare visible on Nick's wall camera remained identical from `11:42` to `11:58 UTC` across LaserOS open, LaserOS closed, and our output off.
   - Treated as non-beam light (likely an indicator LED near the lens), not stray emission.

5. **Remote access note:**
   - RustDesk was installed as a Windows service on Nick's PC earlier on `2026-12-17` (remote session now runs elevated).

## Note added 2026-12-20

The "(twice)" above is how it was reported on the day. The arming step that works, per `HANDOFF.md` and the 2026-12-18 illixir test (`docs/verification/illixir-12-18/NOTES.md`), is: keys ON, E-stop OUT, wait for the white light to flash twice, then press GREEN **once** (once more after about 10 s if it doesn't arm). The original text above is left as recorded.
