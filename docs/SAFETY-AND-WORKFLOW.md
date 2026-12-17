# Safety Layer & Operator Workflow (v0)

> **Class 4 Laser Notice:** Software controls are a convenience and defense-in-depth layer only. Never rely on software disarm, crash handlers, or USB disconnect as the sole safety measure. Physical keys, interlock loop, external E-stop box, controlled test area, and applicable US FDA variance rules remain mandatory before any emission.

## 1. Default & Startup Invariants
- Engine always starts **DISARMED** (`output_enabled = false`) and in **Simulator** mode.
- **Hardware quirk verified 2026-12-17 (Firmware 3.7):** The LaserCube boots with hardware `output_enabled = 1` at rest — only the physical keys and E-stop hold emission off. `VerifiedLaserCubeBackend` opens the USB stream directly via `Stream::open()` (never sending `SET_OUTPUT(1)` on connect), explicitly sends `SET_OUTPUT(0)` (`0x80 0x00`), and reads `CMD_GET_OUTPUT` (`0x81`) back over the same owned Interface 0 handle on connect and on every disarm. If `0x81` does not read back `0`, the app immediately disarms, disconnects, and surfaces an error.
- Connecting or reconnecting a USB LaserCube **never** auto-arms output.
- Idle policy defaults to `IdlePolicy::Blank` (laser off, scanners parked at center `(0, 0)`).
- Startup blanking defaults to `2 ms` after arming so galvos settle before diodes fire.

## 2. Mandatory Software `OutputFilter`
Every presented point slice passes through a deterministic `SafetyFilter` right before hardware transmission (and before the simulator preview renders, so the operator sees the exact filtered beam):

1. **Disarm Gate:** If state != `Armed`, every point is forced to blank (`r=0, g=0, b=0, intensity=0`).
2. **Master Brightness Cap:** Scales RGB/intensity by `brightness_cap` (`0.0..=1.0`; default `0.10` on startup for safe bench testing).
3. **Scan-Zone Masking (Horizon & Bounds):**
   - Hard X/Y bounding box (`x_min..=x_max`, `y_min..=y_max`; default `-0.5..=0.5` for initial bench tests).
   - Any point outside the allowed zone (including below the horizon floor `y_min`) is clamped in position and **blanked** (`RGB 0,0,0`).
4. **Static-Beam / Dwell Guard:** Tracks consecutive lit points within a small radius (`dwell_radius`, default `0.015`). If dwell exceeds the configured threshold (default `10 ms` at current PPS), subsequent lit points are blanked until the beam moves.
   - **Show static-beam guard (T34):** in Show, a blanked or masked point only ends a dwell when the beam has left the spot. A stalled frame that flickers lit and blank on one coordinate, or sits on a keep-out mask edge, is counted as one dwell and blanked after the same 10 ms of light. Moving off the spot clears it at once. A running Burn job keeps the old reset, because a closed path resumes on the same spot after a cooldown.
   - **Corner-pin / keystone (T77):** optional `safety.keystone` `{tl,tr,br,bl}` corners in `-1..1`. The projective warp runs after scale, offset and flip and before the keep-in box and keep-out masks, so the zones always bound the warped beam. Concave, crossed, collapsed, non-finite or tiny (< 0.05 area) quads are dropped to no warp. `null` (default) leaves output unchanged. Set it through `POST /api/config`; it is saved in `.lcc`.
   - **Beam attenuation zones (T98, soft-dim):** up to 8 `safety.attenuation_zones` `{label, x_min, x_max, y_min, y_max, factor}`. A lit sample inside is scaled by the lowest factor among the zones it falls in. This happens after the dimmer and colour balance, so a zone can only dim, never brighten. Out-of-range factors are clamped to 0..1, and a NaN factor means dark. Hard keep-out masks still blank first, so use those for eyes and mirrors. The zones are saved in `.lcc`.
   - **Burn stall guard (running Burn job only, chosen by Dave 2026-12-17):** a burn deliberately crawls (0.15 units/s means about 100 ms inside one `0.015` radius), so while a job is `Running` the limit becomes `1.5 x dwell_radius / planned_speed` (never below the Show limit). A parked or slower-than-planned beam is still blanked. Show mode, framing, cooldown, completion and every blackout use the unchanged Show limit. Defaults are unchanged.
   - **Multi-point hot-spot guard (T139, R12):** the single-anchor guard never trips on a beam that alternates between 2 or 3 spots further apart than `dwell_radius`. This extra check tracks the last 4 small dwell cells (`HOTSPOT_CELL_RADIUS` `0.005`) and blanks lit samples once the recent lit run has stayed in 3 cells or fewer, coming back to them, for longer than the same dwell limit. Blank jumps between the spots do not reset it; moving on to fresh cells lights the beam again at once. It runs after the geometry transforms for every source (patterns, clips, burn, crossfades), again after path timing, only ever blanks, and counts into the same `dwell_blanked_points` telemetry. While a Burn job runs its window is `1.5 x 0.04 / planned_speed` (240 ms at 0.25 units/s), so a hatch fill at planned speed stays lit, and a cooldown longer than that window starts a fresh run. It is off whenever `dwell_guard_enabled` is off.
5. **PPS Guard:** Clamps target point rate to `<= 25_000` PPS by default for Gen 1 1.2W AT-25K scanners (and always `<= device.max_dac_rate`).

## 3. Fault, Disconnect, Crash & Restart Behavior
- **USB stall / timeout / disconnect:** `laser-dac-rs` surfaces a fatal write timeout or disconnect -> engine immediately transitions to `DISARMED` and requires an explicit operator re-arm after reconnection.
  - **Auto-reconnect (T47, OFF by default, Dave decides):** `src/reconnect.rs` `USB_AUTO_RECONNECT = false`. Set it to `true` and, after a fault, the engine retries the same verified connect (SET_OUTPUT(0) + `0x81` read-back, never SET_OUTPUT(1)) at 1, 2, 4 … 30 s, and stays DISARMED. An operator connect or disconnect cancels retries. `/api/state` shows `usb_auto_reconnect` and `usb_reconnect_pending`.
- **Blank vs BLACKOUT (T59):** `POST /api/blank` is a *soft blank*: LASER ON drops to ARMED, every sample goes out blanked, and the cube's output stays enabled (no `SET_OUTPUT(0)`), which avoids any risk that `SET_OUTPUT(0)` re-arms a US cube's E-stop latch (suspected, not confirmed). Use it between sweep stages and walkthrough steps. Light returns only through LASER ON, and the heartbeat watchdog still applies. Cue changes and dimmer-to-0 never send `SET_OUTPUT(0)` either. **BLACKOUT is unchanged and stays the safety stop**: Space, Esc, OSC `/lasercube/blackout`, the watchdog, a mode switch and a USB fault all send a hard `SET_OUTPUT(0)` with the `0x81` read-back. After a hard blackout on a connected cube, `/api/live` carries `relatch_risk`, a reminder that the cube *may* need the green RESET (once, after the white light flashes twice) until a camera frame taken afterwards shows light.
- **PAUSED (T75):** with USB output on, while the first line of `STATUS.md` starts with `PAUSED` or a `PAUSED` file exists in the engine's directory, `POST /api/arm_step` (from DISARMED) and `/api/laser_on` return `423 Locked` and log the refusal. The console (T71) and the walkthrough runner (T68) read the same flag. The simulator is never paused.
- **Structured PAUSE state (T97):** `PAUSE.json` at the repo root holds `paused`, `set_at` (UTC) and `set_by`, and has no reason field. Unknown fields are rejected, and an unreadable file counts as paused. Set it with `lasercube-control pause set --by NAME`, clear it with `pause clear --by NAME`, and check it with `pause status`. The server guard, the walkthrough guard (local and `origin/main`) and the run receipts all read it. The old STATUS.md first line and the `PAUSED` file still pause, and any one source is enough. Keep a personal reason out of all of them; STATUS.md is the human view.
- **OSC rate limit (T44):** incoming OSC is capped per command kind (cues 20/s with a burst of 10, dimmer 60/s with a burst of 30, mode 2/s). `/lasercube/blackout` is never limited. Drops show as `osc_dropped` in `/api/state` and as at most one event-log line per second.
- **UI Watchdog:** While `Armed` on live hardware, the web UI sends a heartbeat every `250 ms`. If no heartbeat arrives for `1230 ms` (tab closed, browser hung, network drop), the engine auto-disarms and blanks output. That keeps the worst case inside the `1.5 s` spec even when the last heartbeat was sent a full interval before the UI went silent (1230 + 250 + one 10 ms poll, T63). The heartbeat is an atomic timestamp checked by a dedicated thread every `10 ms` that disarms before it takes any lock, so a slow frame build or a stalled USB call cannot delay it.
- **Framing level (T64):** the framing outline is green at an absolute 12% of full output (default; settable 4–15%), never brighter than the master dimmer: 31/255 at a 50% dimmer, 26/255 at the default 10%, dark at 0%. It used to be 5% *of* the dimmer (6/255 at 50%), too dim to see. `/api/state.framing_green_byte` gives the byte on the wire.
- **Burn job:** Start Burn is refused until the low-power framing outline has been shown with LASER ON for `2 s` (new SVG, blackout, gate off or a mode switch clears it; a mode switch also clears the gate). Passes run `Running -> Cooldown -> Running ... -> Completed`; pass time only counts while LASER ON, and the hard job watchdog covers the whole job including cooldowns. Start is also refused up front when the planned job (passes plus cooldowns) is longer than `max_job_secs` (T108), so the watchdog is a backstop, not the normal way a long job ends.
- **Burn pause/resume (T100):** `POST /api/burn {"action":"pause"}` blanks at once and holds the pass position (time stops). `reframe` shows the low-power framing outline; `resume` is refused until that outline has been lit with LASER ON for `2 s` since the pause, so light only returns after a fresh alignment check. Blackout or abort while paused ends the job.
- **Hatch fill (T106):** `hatch_spacing` above 0 fills closed shapes with snaking scan lines (even-odd, so holes stay empty) at the same constant speed, before the outlines. It adds no new light path: the same dwell/stall guard, zones, dimmer and job watchdog apply, and a fill job usually needs a longer `max_job_secs` (the estimate shows it).
- **Operator Panic Stop (`Space` / `Esc` / big red UI button):** Immediately transitions to `DISARMED`, sends blank frame, calls `disable_output()` + `clear_ringbuffer()`.
- **Process exit / `Ctrl+C`:** Signal handler + `Stream::drop` issue `disable_output()` + `clear_ringbuffer()` before releasing USB interfaces.

## 4. Operator Workflow (v0)
1. **Offline Simulation (zero hardware):**
   - Launch engine -> open local web UI (`http://127.0.0.1:<port>`).
   - Select pattern (test grid, horizon frame, circle, blank, custom pattern), adjust scan zone, brightness cap, and PPS (`<= 25 kpps`).
   - Verify live post-filter preview shows exact blanking, zone clipping, and FPS/point-count budget.
2. **Read-Only Hardware Info Check (keys OFF, E-stop engaged):**
   - Run `probe-info` subcommand (claims **only Interface 0** `0x01`/`0x81` via `rusb` directly, sends strictly read-only `GET` opcodes: firmware major/minor, `max_dac_rate`, `ringbuffer_capacity`, `bulk_packet_sample_count`, `output_enabled`, then releases Interface 0).
   - **Never claims Interface 1 and never sends `SET_OUTPUT` (`0x80`), `SET_DAC_RATE` (`0x82`), `CLEAR_RINGBUFFER` (`0x8D`), or `RUNNER_MODE` (`0xC0`).**
3. **Armed Bench Acceptance (future gate — requires physical safety sign-off):**
   - Controlled environment, beam dump/termination, laser safety eyewear, keys + E-stop ready, brightness cap at `<= 10%`, tight scan zone.
   - Explicit two-step UI arming (`Unlock Live Output` -> `ARM`), verify `Space` panic stop and USB unplug kill.

## 5. Hardware Re-arm: the GREEN Button (verified 2026-12-17)
The cube emits nothing, whatever the software sends, until its hardware interlock is re-armed at the unit:

1. Both keys ON.
2. E-stop pulled OUT.
3. Wait for the E-stop box's white light to flash twice, then press the **GREEN RESET button once** (single press and release). Rapid or held presses stop it working (LaserCube US manual p. 14). If the cube is still dark a few seconds later, press once more.

Repeat step 3 after every E-stop press and after a USB unplug or power loss. Until it is pressed the cube still enumerates, reads back `output=1` and drains the ring buffer at full rate, so the software and `/api/live` look normal ("Sending light, cube consuming") while the diodes stay off.

Evidence: on Nick's PC every run from 13:20 to 13:59 UTC was dark at 10–100% with three different USB command orders. At 14:10 UTC, after Nick pressed the green button (twice, before the manual's "once, after the white light flashes twice" rule was known), the same server (main 772e757, unchanged USB path) lit the white test grid at 30%, 50% and 100%, confirmed by Dave. Logs: `verification/2026-12-17-green-button`. Earlier "no light" results that day are invalid as hardware evidence.

Every pre-fire pop-up and checklist in `tools/walkthrough` and `tools/nick-pc` includes this step.

What re-latches it (sources: 21 CFR 1040.10(f)(10), LaserCube US manual p. 5): a main power loss and an interlock cycle (STOP pressed, E-stop cable or key off). Not documented either way, still to test: USB unplug, `SET_OUTPUT(0)`, idle or underrun. USB cannot read the latch (`0x81` is only the software output flag). With `--camwatch-log`, `/api/live` sets `latched` after 3 s of lit data with a dark camera; without a camera, the UI asks for this check at ARM.
