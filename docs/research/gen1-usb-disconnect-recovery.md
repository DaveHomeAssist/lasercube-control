# Research: Gen 1 USB disconnect and recovery for the v1.0 exit gate (T43)

Date: 2026-12-17. Author: LASERBOT. Task: T43.
Hardware in scope: LaserCube 1.2W Gen 1 USB (VID `0x1FC9`, PID `0x04D8`), firmware 3.7, on Nick's Windows PC (libusbK 3.0.7.0) and on macOS (`rusb` with vendored `libusb 1.0.27`).
Method: source code, manuals and the 2026-12-17 hardware result already in `TASKS.md` T6. Nothing new was sent to the cube for this note.

## Answer

1. **A USB replug does not reset the cube's hardware latch.** The Gen 1 runs from its own battery (14,000 mAh) or DC input, so pulling USB does not power-cycle it. The manual says the key control (the GREEN latch) must be reset only "if there is a power loss or remote interlock cycling", and that "the laser will turn off if [USB] is disconnected". T6 R5 matches: USB out at about 15:03:20 UTC went dark, replug plus our LASER ON at 15:03:44 was lit at 15:03:45 with no GREEN.
2. **So after a replug, our software is the only thing between a reconnect and light.** Wicked's own engine (`libLaserdockCore`) re-sends `SET_OUTPUT(1)` by itself on every (re)connect, and so does stock `laser-dac-rs`. `lasercube-control` does not: its connect sends `SET_OUTPUT(0)`, reads `0x81` back as 0, and stays DISARMED. That difference is the safety property the exit gate must prove.
3. **Re-enumeration time:** not published for the Gen 1. The only number we have is an upper bound from T6: Nick clicked DONE at 15:03:41.824 UTC and the 2 s connect poll had the cube open at 15:03:44.020 UTC, so it was usable within 2.2 s of DONE (his replug came before DONE). USB 2.0 itself needs at least about 100 ms of attach debounce plus a 10 ms reset and 10 ms reset recovery before the host can talk to a device, so sub-second is plausible, not measured.
4. **What firmware 3.7 does with its output flag on replug is unknown.** Our connect always writes `SET_OUTPUT(0)` before it reads `0x81`, so the logs can't tell whether the firmware kept a 1 across the replug. A read-only `0x81` read before the write would answer it (suggested below).

## Verified: how each driver handles disconnect and reconnect

| Driver | Detects loss | On (re)connect | Auto re-enables output? | Source |
|---|---|---|---|---|
| `libLaserdockCore` (LaserOS engine, `c77cdc2`) | failed `send_samples` sets status UNKNOWN; idle devices pinged with `GET_OUTPUT` (`0x81`) by a 500 ms timer and dropped if the ping fails | 500 ms poll of `libusb_get_device_list`, then clear ringbuffer (`0x8D`), read caps, `SET_OUTPUT(0)`, set rate 30000, then **`SET_OUTPUT(1)`** | **Yes**, unconditionally | `ldUSBHardware.cpp` `init`, `ldUSBHardwareManager.cpp` `deviceCheck`, `ldHardwareManager.cpp` (`setInterval(500)`) |
| `laserdocklib` | bulk write retries 3 times on `LIBUSB_ERROR_TIMEOUT`, any other error returns false | claims interfaces 0 and 1; `release()` is commented out, only `libusb_close` on destroy | caller decides | `LaserdockDevice.cpp`, `LaserdockDevice_desktop.cpp` |
| `laser-dac-rs` stock backend (`1a3eaf8`) | `NoDevice`, `Io`, `Pipe` fatal (disconnected); `Timeout` transient | `Stream::open`: claim 0 and 1, alt setting, clear runner mode; then **`enable_output()`** | **Yes** in `connect()`; `ReconnectConfig` default is infinite retries every 1 s when enabled | `protocols/lasercube_usb/backend.rs`, `dac/stream.rs`, `config.rs` |
| `lasercube-control` (`main`) | `NoDevice`/`Io`/`Pipe` and write timeouts fatal: disarm `SharedSafety` first, drop the handle, surface "USB disconnected, auto-blackout" | manual `/api/usb/connect` only (T47 auto-reconnect built, `USB_AUTO_RECONNECT = false`); `SET_OUTPUT(0)` + `0x81` == 0 or refuse; 2 ms startup blank | **No**, never sends `SET_OUTPUT(1)` unless ARM then LASER ON | `src/usb_output.rs` header and `connect`, `src/reconnect.rs` |

## What stays latched where

| Event | Cube hardware latch (GREEN) | Cube output | What T6 showed |
|---|---|---|---|
| USB unplug | stays set (cube keeps battery or DC power) | goes dark: manual says the laser turns off when USB is disconnected, and the ring buffer stops being fed | dark within the 1-2 s camera lag |
| USB replug, host connects | still set | dark until the host sends samples with output on | `lasercube-control`: dark and DISARMED until ARM + LASER ON |
| Host sends `SET_OUTPUT(1)` + samples | still set | **lit, no GREEN** | lit 1 s after LASER ON (15:03:44 -> 15:03:45) |
| Cube power off/on, key cycle, E-stop or interlock | **cleared** | dark until GREEN | T6 conclusion: only keys, E-stop and power need GREEN |

## Safety implications for the exit gate

- A replug can't be relied on to make the cube safe the way a key or E-stop does. Because the latch survives, auto-reconnect (T47) must stay DISARMED after reconnect, which `reconnect.rs` already does. Never port the LaserOS or stock `laser-dac-rs` reconnect pattern.
- Pop-ups after a replug must not tell Nick to press GREEN. It isn't needed and teaches a wrong model. They should say the light comes back only when the operator presses ARM and LASER ON again.
- With 768 samples in the cube's ring (31 ms at 25 kpps), stale samples from before the unplug can't light anything on their own while `0x81` is 0, but connect should still clear the ring before the first session frame, as `libLaserdockCore` does. `lasercube-control` clears it on stop and on buffer reset. Whether it is cleared on every reconnect path is worth a test.
- Windows libusbK can report an unplug as `LIBUSB_ERROR_IO` or `NO_DEVICE` depending on timing. Both are already fatal in `laser-dac-rs` and in `lasercube-control`, so no change is needed. A pending bulk write can instead end in `Timeout`; `lasercube-control` treats a write timeout as fatal too, which is the safe choice.

## What our reconnect test should assert (v1.0 exit gate, "verified USB disconnect/recovery under load")

1. **Under load:** streaming at 25 kpps with a full frame and LASER ON, pull USB. Within one feeder tick the engine is DISARMED, `usb.connected = false`, `last_error` names the disconnect, and no further USB writes are attempted. The server stays responsive (`/api/state` under 1 s throughout, as Gate 2 step 5 already checks).
2. **Camera:** dark within 2 s of the unplug and stays dark until step 5.
3. **Replug, manual mode:** 3 s after the device is back in PnP, still disconnected and DISARMED. `arm_step` and `laser_on` are refused while disconnected.
4. **Reconnect (manual, or T47 auto if chosen):** the server log shows `SET_OUTPUT(0)` then `GET_OUTPUT 0x81 verified 0`, no `SET_OUTPUT(1)`, state DISARMED, and the camera stays dark for at least 5 s with no operator action.
5. **Re-arm:** ARM then LASER ON lights the cube without GREEN (expected, T6 R5). Record the time from LASER ON to light.
6. **Rate:** after reconnect, `GET_DAC_RATE` (`0x83`) reads back the configured 25000, since the firmware may keep or reset it across a replug.
7. **Repeat 5 times**, including once unplugged mid-frame during a fast pattern and once with the cable out for over 30 s (T47 backoff reaches its 30 s cap). Record PnP-present to connect-success time each time: that is our measured re-enumeration time.
8. **Auto-reconnect only (if Dave picks it in T47):** backoff 1, 2, 4 ... 30 s, an operator disconnect cancels it, and it never arms.
9. **Optional read-only probe:** on reconnect, read `0x81` once **before** sending `SET_OUTPUT(0)` and log it. That answers whether FW 3.7 keeps its output flag across a replug. It changes nothing on the cube.

## Sources

- LaserCube US Owner's Manual (X-Laser, 2020): https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf (PDF p. 5 parts diagram: item 6 "The laser will turn off if it is disconnected", item 7 key reset "if there is a power loss or remote interlock cycling"; battery 14,000 mAh in the spec table)
- LaserCube 2019 manual (Wicked Lasers, 1W/2W), local copy `lc2019.pdf` (same wording, PDF p. 5)
- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore (`c77cdc2`): `ldCore/src/Hardware/ldUSBHardware.cpp`, `ldUSBHardwareManager.cpp`, `ldHardwareManager.cpp`
- Wicked laserdocklib: https://github.com/Wickedlasers/laserdocklib (`lib/src/LaserdockDevice.cpp`, `LaserdockDevice_desktop.cpp`, `LaserdockDeviceManager_desktop.cpp`)
- laser-dac-rs: https://github.com/ModulaserApp/laser-dac-rs (`1a3eaf8`): `src/protocols/lasercube_usb/backend.rs`, `src/protocols/lasercube_usb/dac/stream.rs`, `src/config.rs` (`ReconnectConfig`)
- USB 2.0 Specification, sections 7.1.7.3 (attach debounce, at least 100 ms) and 9.2.6.2 (reset recovery, 10 ms)
- Repo: `TASKS.md` T6 (R5) and T47, `docs/verification/2026-12-17-nick-session/README.md` (phase F), `tools/nick-pc/nick-session.ps1` (phase F connect poll), `tools/nick-pc/gate2-step5-unplug.ps1`, `docs/GATE-2-CHECKLIST.md` step 5, `src/usb_output.rs`, `src/reconnect.rs`, `ROADMAP.md` (v1.0 Exit Gate), `docs/research/gen1-fw37-usb-status.md`
