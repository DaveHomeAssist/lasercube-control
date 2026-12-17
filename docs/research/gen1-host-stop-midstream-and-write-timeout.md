# Research: what a Gen 1 cube (fw 3.7) does when the host stops mid-stream, and a safe data-write timeout for T159 (T160)

Date: 2026-12-17. Author: LASERBOT. Task: T160 (feeds T159).
Hardware in scope: LaserCube 1.2W Gen 1 USB (fw 3.7, ring 768 samples, bulk packet 64 samples, max rate 64 kpps as read on 2026-12-17), Nick's PC (libusbK 3.0.7.0) and macOS (rusb / libusb 1.0.27).
Method: our code (`src/usb_output.rs`, `src/server.rs`, `src/dac_router.rs`, `examples/light_probe.rs`), the 2026-12-17 Nick session evidence (T6 run 2 camwatch), `laser-dac` 0.14.2 and upstream `main` `1a3eaf8` (PR #50), `laserdocklib`, `libLaserdockCore`, the X-Laser US manual, LaserOS docs, web search for community reports. Nothing was sent to the cube for this note.

## Answer

1. **Underrun behaviour with a lit tail is not documented anywhere public, and we have not measured it.** No Wicked doc, LaserOS page, `laserdocklib`, `libLaserdockCore`, `laser-dac-rs` comment or community thread says whether fw 3.7 blanks, repeats the ring, or holds the last sample when the host stops feeding it. Upstream `laser-dac-rs` PR #50 (merged 2026-12-16) lists exactly this as an open item: "Bench check of what a LaserCube emits when its ring runs empty or output is disabled with points queued."
2. **What we did verify (T6 run 2, camera):** an 8 s underrun with output ON stayed dark and the ring reported fully empty afterwards (`ring_free=768`), so the firmware does consume the ring to empty and does not refill it from anywhere. But the probe sent a 300 ms black tail first, so this only proves "a black tail stays black". It does not tell us what a lit last sample does.
3. **Pulled cable: dark, verified to camera resolution.** Manual p. 5 item 6: "The laser will turn off if it is disconnected". T6 R5: grid lit, USB pulled about 15:03:20 UTC, dark on camera (1 to 2 s camera lag, so the true figure is somewhere between one ring drain, about 31 ms, and 2 s). The GREEN latch survives (T43).
4. **Crashed or hung host: the cube cannot tell it from an underrun.** USB stays enumerated and VBUS stays up, so the device sees the same thing as case 1 and keeps its output flag ON (T6 R1: after the server was killed, a fresh process lit the beam with no GREEN). A hung process is the worst case, because our own 1.23 s watchdog lives in the same process.
5. **Safe T159 value: keep 500 ms as the floor, but make it rate-scaled: `timeout = max(500 ms, 4 x (ring + packet) / rate)`.** At our 25 kpps that is 500 ms (15x the 33 ms longest legitimate wait); at the router's 1 kpps floor it is 3.3 s, which a fixed 500 ms would turn into a disconnect loop. Details below.

## The numbers

| Quantity | 25 kpps | 30 kpps | 1 kpps (router floor) | Source |
|---|---|---|---|---|
| Ring drain, 768 samples | 30.7 ms | 25.6 ms | 768 ms | ring read on Nick's cube (`ring=Some(768)/Some(768)`, T6) |
| Longest legitimate write block, ring + 64-sample packet | 33.3 ms | 27.7 ms | 832 ms | laser-dac PR #50 formula `(ring + transfer) / rate` |
| `laser-dac` 0.14.2 data write timeout | none (0 = forever) | none | none | `dac/stream.rs`, `DATA_TIMEOUT = Duration::ZERO` |
| `laser-dac` main (PR #50, unreleased) | 1.067 s | 1.055 s | 2.66 s | `2 x (ring + transfer) / rate + 1 s` |
| `laserdocklib` `send()` | none (timeout 0, 3 retry strikes on TIMEOUT) | none | none | `LaserdockDevice.cpp` |
| Recommended T159 | **500 ms** | **500 ms** | **3.33 s** | this note |
| UI watchdog to software off | 1.23 s (spec 1.5 s) | same | same | `server.rs` `WATCHDOG_TIMEOUT`; T6 measured 1506/1513 ms to camera-off path |
| Control endpoint timeout (SET_OUTPUT(0), 0x81) | 1000 ms | 1000 ms | 1000 ms | `protocol.rs` `CONTROL_TIMEOUT` |

## Per-failure behaviour

Legend: **V** verified (code, doc or our own camera), **U** unverified firmware internals.

| Failure | What the host sees | What the cube does | Time to dark | Status |
|---|---|---|---|---|
| 1. Underrun: host stops sending, USB enumerated, output ON | Nothing (no error); writes just stop | Consumes ring to empty (V, `ring_free=768` after 8 s). With a black tail: stays dark (V). With a lit tail: blank, repeat, or hold last sample? (U, undocumented) | Black tail: dark. Lit tail: unknown; at best about 31 ms (25 kpps) | V for black tail, U for lit tail |
| 2. Pulled cable | Next write or control call fails `NoDevice` / `Io` / `Pipe`, classed Fatal, DISARMED at once (T85 tests) | Laser turns off (manual p. 5); GREEN latch stays set (T43, T6 R5) | Dark within camera lag (1 to 2 s); firmware latency itself unknown | V (camera), U (exact ms) |
| 3a. Host process crashes or is killed | OS releases the interface; device sees no bus event | Same as case 1, output flag stays ON (V, T6 R1 relit with no GREEN) | Same as case 1 | V for flag, U for lit tail |
| 3b. Host process hangs holding the handle | Nothing; our in-process watchdog cannot run if the whole process is stuck | Same as case 1 | Same as case 1 | U |
| 4. Stalled bulk write (device NAKs forever) | 0.14.2: writer thread blocks forever, no error. After T159: `rusb::Error::Timeout` (or a short count, see below) within the bound | If the ring is still draining, it drains (case 1). If the firmware itself is wedged, its light state is unknown and the control endpoint may not answer | Depends on firmware; our only levers are SET_OUTPUT(0) (if control still answers) and the hardware E-stop | U |

What this means for safety: until the bench test below passes, assume the worst case (a held lit sample, i.e. a static dot) for cases 1, 3 and 4. Our current mitigations already help a lot: every disarm path sends `blank_frame()` and then SET_OUTPUT(0) with an `0x81` read-back, so a clean stop never ends on a lit sample. The exposed cases are a crash, a hang, or a stall in the middle of lit content.

## Recommended T159 timeout

```
data_write_timeout = max(500 ms, 4 x (ring_capacity + bulk_packet_samples) / rate)
ring_capacity: device-reported (0x89); if 0, use 4096 like upstream PR #50
rate: slowest rate programmed since the last ring clear (upstream's slowest_rate_in_ring)
```

Why 500 ms is right at 25 to 30 kpps:

| Check | 500 ms | Verdict |
|---|---|---|
| False-positive margin over the longest legitimate block (33.3 ms at 25 kpps) | 15x | Safe. Windows DPC / scheduler hiccups are normally a few ms; T141 had to discount test-runner silences of 50 ms or more, so 500 ms rides out a 10x worse host hiccup |
| Cost of a false positive | A show drop with no auto-reconnect (D3 option A) | Must be rare, so do not go lower than about 250 ms |
| Detection inside the 1.5 s budget | 500 ms detect + up to 1000 ms SET_OUTPUT(0) control timeout = 1.5 s worst case | Fits. And blackout already does not wait on the writer thread, and the 1.23 s watchdog runs in parallel |
| Effect on light | None if the firmware drains dark (light ends about 31 ms after the last accepted packet, long before any timeout). If it holds a dot, no timeout value is the barrier: SET_OUTPUT(0) is | The timeout is a detection and thread-recovery tool, not the light barrier |
| Fixed 500 ms at the 1 kpps router floor | Below the 832 ms legitimate block | Would false-fault every write; hence the rate term. 4x gives 3.33 s at 1 kpps |

Why not just take upstream's `2 x wait + 1 s` (about 1.06 s): it leaves only 0.44 s of the 1.5 s spec for the disarm round trip, and our rate is capped at 25 kpps so we do not need its very conservative floor.

What T159 should do on a timeout (order matters):
1. Disarm `SharedSafety` first (no lit sample may follow), increment `usb_drops`, record `idle_ms_before_fault`.
2. Try SET_OUTPUT(0), then `0x8D` clear ring, then read `0x81`; each bounded by the 1000 ms control timeout. Log each result. PR #50 notes upstream does output-off then ring-clear unchecked, and skips the clear if output-off fails; we should attempt the clear regardless.
3. Treat a **short count** as a timeout too: PR #50 found rusb returns a timed-out, partly accepted transfer as a short count, which looked like `Io` (pulled cable) before the fix.
4. Drop the handle, stay DISARMED, no auto re-enable (T43 rule).

Implementation route: backport PR #50's `data_write_timeout` into our local patch with our factor (4) and floor (500 ms) as constants, or adopt laser-dac 0.14.3 when it ships and wrap it. PR #50 also adds `Error::stall()` / `StallKind::WriteTimeout`, which tells a wedged device from a pulled cable and maps directly to `usb_drops` categories.

## Bench test (one step, Nick's PC, camera on the tower)

Goal: answer case 1 with a lit tail, which also answers 3a, 3b and most of 4.

1. Add a `light_probe` variant `lit-stop`: SET_OUTPUT(1); stream a small green square at level 64 for 4 s, built so **the last sample sent is a lit point at a known off-centre corner**; then send nothing for 8 s with output ON; print `0x81` and `0x8A`; then send a 300 ms black tail and SET_OUTPUT(0). Run it in Nick's next hands-on session with the beam on the tower target and a hand on the E-stop.

Read the camera: dark within about 2 s means **drains dark** (good); the square keeps drawing means **repeats the ring**; a single bright dot at the corner means **holds the last sample** (bad: then T159, crash and hang all need the SET_OUTPUT(0) path to be the primary barrier, and a static-dot dwell is a real hazard). Optional second run in the same session: Task Manager "End task" on the probe while lit (case 3a) to confirm it matches.

## Sources

- Our evidence: `docs/verification/2026-12-17-nick-session/README.md` (T6 run 2: R1 server killed with output on, R2 idle probe `IDLE END out=Some(1) ring_free=Some(768)`, R5 unplug and replug), T6 camwatch notes in `TASKS.md` (dark 0-6 px, lit 360-745 px, camera lag 1-2 s), `examples/light_probe.rs` (idle variant sends 300 ms black before idling).
- Our code: `src/usb_output.rs` (`classify_write_error`, blackout independent of the writer), `src/server.rs` (`WATCHDOG_SPEC` 1500 ms, `WATCHDOG_TIMEOUT` 1230 ms), `src/dac_router.rs` (pps clamp 1000..25000), `src/safety.rs` (`DEFAULT_MAX_PPS` 25000).
- `laser-dac` 0.14.2 (crates.io, our Cargo.lock): `src/protocols/lasercube_usb/dac/stream.rs` (`DATA_TIMEOUT = Duration::ZERO`), `protocol.rs` (`CONTROL_TIMEOUT` 1000 ms, `0x89`, `0x8A`, `0x8D`, `0x8E`).
- `laser-dac-rs` PR #50 "bound usb stall timeouts", merged 2026-12-16 (`1a3eaf8`): https://github.com/ModulaserApp/laser-dac-rs/pull/50 (formula, 768/64 measured, short-count bug, open bench item).
- `laserdocklib` `lib/src/LaserdockDevice.cpp` `send()` (bulk transfer timeout 0, 3 TIMEOUT strikes).
- LaserCube US Owner's Manual (X-Laser): https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf (p. 5 item 6 USB disconnect turns the laser off; item 7 key reset on power loss or interlock cycling).
- Microsoft, "Find what makes audio late on your PC (DPC latency)": https://microsoft.github.io/MIDI/kb/dpc-latency/ (driver waits of 1 ms or more are already "late"; scale of normal host hiccups).
- Related notes: `docs/research/gen1-usb-disconnect-recovery.md` (T43), `docs/research/gen1-usb-drops-field-checklist-d3.md` (T153).
