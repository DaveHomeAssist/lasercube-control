# Research: why Gen 1 USB sessions drop, a field checklist, and D3 (T153)

Date: 2026-12-17. Author: LASERBOT. Task: T153 (informs D3 / T47).
Hardware in scope: LaserCube 1.2W Gen 1 USB (VID `0x1FC9`, PID `0x04D8`, Full Speed 12 Mbit/s, Micro-USB, bus-powered config `MaxPower=500 mA`), firmware 3.7, on Nick's PC (`DESKTOP-OAURU90`, Intel USB 3.0 xHCI root hub port 2, `usbccgp` composite + libusbK 3.0.7.0 on interfaces 0, 1, 2) and on macOS (`rusb` with vendored libusb 1.0.27 via `libusb1-sys 0.7.0`).
Method: our code (`src/usb_output.rs`, `src/reconnect.rs`, `src/server.rs`), `laser-dac 0.14.2` source, the 2026-12-17 verification files, Microsoft and USB-IF docs, libusb/libusbK docs and issues. Nothing was sent to the cube for this note (`STATUS.md` is `PAUSED`).

## Answer

1. **No unplanned drop has been recorded yet.** Every disconnect in the 2026-12-17 evidence (Gate 2A unplug, T6 R4 server reconnect, T6 R5 replug) was induced on purpose. So this note ranks likely causes from the setup we know and from general USB practice; it is not a post-mortem of a real drop.
2. **Most likely causes on Nick's PC:** Windows USB power management (selective suspend, "Allow the computer to turn off this device"), because our server sends **no USB traffic while DISARMED** (`docs/LIVE_MONITOR.md`: no samples and no read-backs while disarmed), so an idle connected cube is exactly what selective suspend targets. Then the Micro-USB connector being knocked.
3. **Most likely causes at venues:** mechanical (Micro-USB has no latch), cable length and quality (passive USB 2.0 is capped at 5 m by the 26 ns delay budget; extensions and cheap cables eat that budget), unpowered hubs, and ground loops / EMI between an AC-powered laptop, the cube's DC supply and stage power (dimmers, hazers, moving heads, switching supplies).
4. **D3 recommendation: keep auto-reconnect OFF for v1.0 (option A), and add the runtime opt-in (option C, default off, with a flap limit) before the first real venue.** Auto-reconnect as built is transport re-attachment only (re-open, `SET_OUTPUT(0)`, `0x81 == 0` check, stay DISARMED) and is safe. Auto re-ARM or auto LASER ON must never exist: T6 R5 proved a replug leaves the cube's GREEN latch set, so after any reconnect the cube is one ARM + LASER ON away from light with no hardware step.

## Ranked causes

Likelihood is a judgement from the evidence above (H = high, M = medium, L = low). "Signature" is what our logs and Windows would show.

| # | Cause | Nick's PC | Venue | Signature in our logs | Fix / mitigation | Source |
|---|---|---|---|---|---|---|
| 1 | Windows USB selective suspend / hub power-off while the cube is idle (DISARMED = zero traffic) | H | H (laptops on battery are worse) | `USB device error: ...` (NoDevice, Io or Pipe) on the first transfer after an idle period, often at ARM or connect; Kernel-PnP shows the device re-added | `powercfg` selective suspend off (AC and DC), untick "Allow the computer to turn off this device to save power" on the cube and its root hub, High/Ultimate performance plan, no sleep | Microsoft Teams Rooms selective suspend article (disconnects after wake, `powercfg` GUIDs); WinUSB power management (`DeviceIdleEnabled`, `AUTO_SUSPEND`); libusbK power-policy example |
| 2 | Micro-USB plug knocked or strained (no latch, cube on a stand or truss) | M | H | NoDevice + Kernel-PnP removal at the same second; often seen as intermittent drops when the cable moves | Short right-angle or straight cable with strain relief: tape/velcro the cable to the cube's stand within 10 cm of the plug, leave a service loop | USB Micro-B has no locking feature (connector design); field practice |
| 3 | Cable too long or poor: passive extension past 5 m, cheap thin or unshielded cable, active extender of unknown quality | L (if the stock short cable is used) | H | Drops under load (streaming lit), Io or Pipe errors, or failed enumeration ("device not recognized") | Max 3 m good shielded USB 2.0 cable directly to the PC; for longer runs use a powered active USB 2.0 repeater or a powered hub at the far end, or better, put the show PC near the cube and control it over the network (OSC/Companion) | USB 2.0 spec section 7.1.19 (26 ns, 5.2 ns/m, so 5 m); USB-IF propagation delay white paper; at most 5 hubs |
| 4 | Unpowered hub, front-panel port, dock or USB-C dongle in the path | M (if used) | M | Same as 3; drops when other devices on the hub draw power | Rear motherboard port (Nick's is root hub port 2, keep it); no unpowered hubs; if a hub is needed, a powered one | USB topology rules; hub repeater delay (USB-IF white paper) |
| 5 | Ground loop between AC laptop, cube DC supply and stage power; EMI from dimmers, hazer heaters, moving-head and LED switching supplies, audio amps | L (home) | M to H | Io/Pipe errors or NoDevice resets that correlate with a dimmer move, hazer cycle, strobe or amp peak; no cable movement | Run the cube on its internal battery for the show (floats it), or put laptop and cube on the same power strip/circuit; clip-on ferrites at both cable ends; keep USB away from DMX/power/dimmer feeds; a galvanic USB isolator built on ADuM4160 (full/low speed only, which matches the cube's 12 Mbit/s) | Thunder Laser: ground loops and noise causing USB dropouts on lasers; Analog Devices ADuM4160 (USB 2.0 full/low speed isolator) |
| 6 | Cube power: battery low or DC supply brownout, cube power cycled by a smart plug / venue power | L | M | NoDevice; when the cube returns the GREEN latch is **cleared** (power loss), unlike a pure USB drop | Charge before the show, run on mains + battery, never on a switched circuit; ask T11's smart-plug question again for venues | Cube manual (key reset needed after power loss), T43 note |
| 7 | PC sleep, hibernate, Windows Update restart, USB driver reinstall | M | M | Every USB handle drops at once; server log gap; the watchdog blackout fires first if a browser is armed | Power plan never sleeps on AC, pause Windows Update during shows, Focus/Do Not Disturb | Microsoft power options |
| 8 | Host software stall: blocked data write | L | L | No error string; the feeder stops, then the 1.23 s UI watchdog or the separate blackout path fires. `laser-dac 0.14.2` writes data with `DATA_TIMEOUT = Duration::ZERO` (no timeout, `dac/stream.rs:20`), so our "write timeout (device stalled)" branch only fires for 1000 ms control writes | Already covered: blackout does not wait on a blocked USB call (`src/server.rs:1329`). Watch item for T63 (watchdog worst case 1.76 s) | `laser-dac` source; our `usb_output.rs:193-209` |
| 9 | libusbK 3.0.7.0 (2014) self-signed driver on a composite device; Windows feature update replacing or disabling it | L | L | Connect fails with "device not found" or Access errors after an update; no drop mid-show | Re-check Device Manager after Windows updates; keep the Zadig/libusbK install steps in the operator doc | `docs/verification/lasercube-usb-verification-12-17.md` |
| 10 | macOS host: kernel panic in IOUSBHostFamily on `libusb_claim_interface` with a device that has an isochronous endpoint (reported on macOS 26.3.1 with libusb 1.0.29) | n/a | L (Mac shows only) | Whole Mac crashes, not a clean drop | The Gen 1 has one: interface 1 alt 0 is an isochronous OUT endpoint (`lasercube-descriptors.txt` line 38), and we claim interface 1. Test once on the Mac show machine before trusting it; we vendor 1.0.27, but the bug is in Apple's kernel driver, so the libusb version may not matter | libusb issue #1762 |

Noted and not ranked: our own read-back failures never disconnect (`docs/LIVE_MONITOR.md`: a failed 400 ms read-back only sets `last_usb_error`), and rusb `Timeout` on a non-write call is classed Transient, so neither can cause a false drop.

## How to diagnose a drop from our logs

Our fault path (`record_fault`, `usb_output.rs:325`) logs at ERROR, disarms, sets `usb.connected=false` and stores the message in `last_usb_error`; the engine then blacks out with that reason in the Session Log (Export Log gives a tab-separated file with UTC times).

| What the log says | Then check | Most likely |
|---|---|---|
| `USB device error: USB error: No such device (it may have been disconnected)` | Windows Kernel-PnP log for `VID_1FC9&PID_04D8` removal/arrival at the same second | Physical: cable, plug, hub, power, ESD reset (causes 2 to 6) |
| `USB device error: USB error: Input/Output Error` or `... Pipe error` with **no** PnP removal | What changed on stage at that time (dimmer, hazer, strobe, amp); cable route | EMI / ground loop or marginal cable (3, 5) |
| First error comes at ARM or connect after a long DISARMED idle | Power plan, selective suspend, Device Manager power tab | Selective suspend (1) |
| Gap in the server log, every device dropped, PC clock jumps | System log: Kernel-Power, sleep/resume events | PC sleep or update (7) |
| No USB error, but `UI heartbeat watchdog expired` or a blackout by watchdog | `/api/live` `sps` and ring fill just before | Host stall (8) or browser/network |

Windows command for the PnP side (read-only, PowerShell):

```
Get-WinEvent -LogName 'Microsoft-Windows-Kernel-PnP/Configuration' -MaxEvents 200 |
  Where-Object { $_.Message -match 'VID_1FC9&PID_04D8' } |
  Select-Object TimeCreated, Id, Message | Format-List
```

Gap worth closing in code (small, suggest as a row): the fault message does not record **how long the session had been idle (DISARMED, no traffic)** before the error or the cumulative drop count. Adding `idle_ms_before_fault` and `usb_drops` to `/api/live` and the log line would separate cause 1 from causes 2 to 5 at a glance.

## Field checklist (printable)

**A. Nick's PC / show laptop, once (Windows)**
1. Power plan: High performance (or Ultimate), sleep Never on AC, display off is fine.
2. Selective suspend off on both power sources (admin PowerShell):
   `powercfg /SETACVALUEINDEX SCHEME_CURRENT 2a737441-1930-4402-8d77-b2bebba308a3 48e6b7a6-50f5-4782-a5d4-53bb8f07e226 0`
   `powercfg /SETDCVALUEINDEX SCHEME_CURRENT 2a737441-1930-4402-8d77-b2bebba308a3 48e6b7a6-50f5-4782-a5d4-53bb8f07e226 0`
   `powercfg /SETACTIVE SCHEME_CURRENT`
3. Device Manager: on the cube's composite device and on every "USB Root Hub (USB 3.0)", Power Management tab, untick "Allow the computer to turn off this device to save power".
4. Confirm the three cube interfaces still show libusbK 3.0.7.0 (after any Windows update too).
5. Pause Windows Update and notifications for the show window.

**B. Cabling and strain relief**
1. Cube straight into a rear motherboard port (Nick: root hub port 2 as today). No unpowered hub, dock or dongle.
2. Good shielded USB 2.0 Micro-B cable, 3 m or less. Never chain passive extensions. Longer run: powered active repeater, or move the PC to the cube and control it over the network.
3. Strain-relieve the Micro-USB plug to the stand within 10 cm, with a slack loop so a pull hits the tie, not the plug.
4. Route USB away from dimmer, power and DMX feeds; cross them at right angles. Clip-on ferrite at each end of the cable.
5. Label the cable and the port.

**C. Power and EMI**
1. Charge the cube fully. For shows, prefer cube on battery (floats it from stage ground), or laptop and cube on the same strip/circuit.
2. Never put the cube or the PC on a switched, dimmed or smart-plug circuit.
3. If drops correlate with stage gear, add a USB isolator (ADuM4160 class, full speed) between PC and cube.

**D. Pre-show test (keys OFF, DISARMED, beam not needed)**
1. Connect, check `0x81 = 0` and `usb.connected=true`.
2. Leave it DISARMED and idle for 10 minutes, then confirm it is still connected (catches selective suspend).
3. Wiggle the cable at both ends gently and flex the strain relief: no drop.
4. Run the full lighting rig (dimmers through a chase, hazer on, strobes, amps up) for 5 minutes with the cube armed on the Test Grid, keys OFF: no drop, `sps` steady.
5. Export the Session Log and keep it.

**E. Live-show recovery (one drop)**
1. Output is already dark and DISARMED. Do not touch the cube's keys or GREEN.
2. Look at the reason line. NoDevice: reseat the cable at both ends. Io/Pipe: note the time and what was happening on stage.
3. Reconnect (button or `/api/usb/connect`); confirm `0x81 = 0` and DISARMED.
4. Remember: after a USB-only drop the cube's latch is **still armed**. ARM + LASER ON will light it with no GREEN. Check line of sight first.
5. Second drop in the same show: stop using that cable/port; swap cable, then port. Three drops: end the laser part of the show and log it.

## D3: auto-reconnect on or off

**Two different things must not be confused:**

| Behaviour | Safe? | Status |
|---|---|---|
| Transport re-attachment: re-open the handle, `SET_OUTPUT(0)`, `0x81` read back as 0 (or refuse), stay DISARMED | Yes. Never emits light; T85 tests prove it (`tests/usb_recovery.rs`) | Built, `USB_AUTO_RECONNECT = false` |
| Auto re-ARM, auto LASER ON, or resuming the last cue after a reconnect | **Never.** The cube's GREEN latch survives a USB replug (T6 R5, T43), so the hardware gives no second barrier; stock libLaserdockCore and laser-dac do send `SET_OUTPUT(1)` on reconnect, which is exactly what we must not copy | Must not be built; keep the compile-time assert style guard |

**Recommendation: A for v1.0, then C before venues.**
- **v1.0: keep it off (A).** A manual reconnect makes every drop visible and forces a look at the cable. Until we have the idle-time and drop-count fields and a real drop on record, silent recovery would hide the very evidence this note asks for. Safety is the same either way, since neither path lights the cube.
- **Before the first venue show: add the opt-in (C), default off.** A `--usb-auto-reconnect` / UI switch, with these rules:
  1. Re-attachment only, always through the existing connect path; never ARM, never `SET_OUTPUT(1)`, never resume a cue.
  2. A flap limit: after 3 drops in 10 minutes stop retrying and show "USB unstable: check cable" (a flapping plug or noisy ground should not re-enumerate forever).
  3. A loud banner on every reconnect: "Reconnected, DISARMED. The cube's latch may still be armed: ARM + LASER ON will light it without GREEN."
  4. Every drop and reconnect logged with reason, `idle_ms_before_fault` and a running count.
  5. Keep the 1 s to 30 s backoff; 1 s first retry fits a show.

## Open items

- No drop has been observed on Nick's PC; T57 state (e) (selective suspend allowed) would show directly whether the cube survives suspend. Worth noting the result against cause 1.
- Whether the Zadig-installed libusbK INF on Nick's PC enables `AUTO_SUSPEND` is not verified; the `powercfg` and Device Manager steps cover it either way.
- Whether the cube's DC adapter is earthed (3-pin) is unknown; it decides how much the battery option helps.

## Sources

- Microsoft Learn, "The USB Selective Suspend status is Unhealthy" (Teams Rooms; disconnects after wake; `powercfg` GUIDs): https://learn.microsoft.com/en-us/microsoftteams/devices/pmpsignal-usb-selective-suspend
- Microsoft Learn, WinUSB Power Management (`DeviceIdleEnabled`, `AUTO_SUSPEND`, `SUSPEND_DELAY`): https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/winusb-power-management
- Microsoft Support, Change selective suspend settings: https://support.microsoft.com/en-us/windows/-change-selective-suspend-settings-a2312cb1-56ae-4174-9eb3-7c66461c6c19
- libusbK, power-policy-suspend example (AUTO_SUSPEND / SUSPEND_DELAY per device): https://libusbk.sourceforge.net/UsbK3/power-policy-suspend_8c-example.html
- USB-IF, Propagation Delay between Host Transceivers and Downstream Ports (26 ns, 5.2 ns/m, 5 m): https://usb.org/sites/default/files/Propagation_Delay_between_Host_Transcievers_and_Downstream_Ports.pdf
- HwB, Cable length limits by interface (USB 2.0 about 5 m per passive segment, at most 5 hubs): https://www.hardwarebook.info/Cable_Length_Limits
- Thunder Laser, Electrical Noise, Ground Loops, and USB Communication: https://www.thunderlaserusa.com/knowledge/electrical-noise-ground-loops-and-usb-communication
- Analog Devices, ADuM4160 USB full/low speed digital isolator: https://www.analog.com/en/products/adum4160.html
- libusb issue #1762, kernel panic in `libusb_claim_interface` on macOS 26.3.1 with an isochronous endpoint: https://github.com/libusb/libusb/issues/1762
- `laser-dac 0.14.2` `src/protocols/lasercube_usb/dac/stream.rs` (`DATA_TIMEOUT = Duration::ZERO`) and `protocol.rs` (`CONTROL_TIMEOUT = 1000 ms`)
- This repo: `src/usb_output.rs` (error classes, `record_fault`), `src/reconnect.rs`, `src/server.rs:1184-1200`, `docs/DECISIONS-PENDING.md` D3, `docs/LIVE_MONITOR.md`, `docs/verification/lasercube-usb-verification-12-17.md`, `docs/verification/lasercube-descriptors.txt`, `docs/verification/2026-12-17-nick-session/README.md`, `docs/research/gen1-usb-disconnect-recovery.md` (T43)
