# Research: keeping the cube dark when our server hangs (T163)

Date: 2026-12-17. Author: LASERBOT. Task: T163 (follows T160, T43; feeds T162 and the v1.0 exit gate).
Hardware in scope: LaserCube 1.2W Gen 1 USB (fw 3.7, VID:PID 0x1FC9:0x04D8, commands as bulk on Interface 0 endpoints 0x01 / 0x81, samples on Interface 1 endpoint 0x03), US unit with E-stop box, Nick's PC (Windows, libusbK 3.0.7.0) and macOS (rusb / libusb 1.0.27).
Method: our code (`src/server.rs`, `src/usb_output.rs`, `src/probe.rs`), `laser-dac` 0.14.2 (`protocols/lasercube_usb/protocol.rs`), the T6 / T43 / T160 evidence, the LaserCube US manual and Wicked / LaserOS pages, libusb issue tracker, OS docs, Pangolin and Ether Dream docs. Nothing was sent to the cube for this note.

## Answer

1. **The problem is real and only half covered today.** T160 and T6 R1: a crashed or hung process looks like an underrun to the cube, the output flag stays ON, and our 1.23 s watchdog lives in the same process. Until T162 (`lit-stop`) shows the firmware drains dark, assume a hang mid-content can leave a lit shape or a held dot.
2. **A second process cannot reliably reach the cube while the server holds Interface 0, so the watchdog must kill first, then blackout.** On macOS and Linux the interface claim is exclusive (a second claim fails). On Windows with libusbK a second claim may wrongly succeed (libusb issue #807), but the hung server's pending read on the same 0x81 pipe can swallow the reply, so it is not a barrier we may rely on. The working pattern is a small **supervisor ("dark-keeper") process** that owns the server as a child, watches a heartbeat from the server's safety loop, and on a miss kills the server, waits for the handle to be released, then opens 0x1FC9:0x04D8, claims Interface 0 and sends `SET_OUTPUT(0)`, `0x8D` (clear ring) and reads `0x81` to verify.
3. **OS supervision alone is not enough.** launchd, Windows Services / Job Objects and systemd restart or kill a process, but killing the server does not darken the cube (T6 R1: a fresh process relit with no GREEN). It only helps when paired with the post-kill blackout step, or if T162 proves the firmware drains dark.
4. **The only path that survives an OS freeze is hardware outside the PC.** Two variants: (a) a **USB line-break watchdog** (a microcontroller plus relay that opens the cube's USB cable when heartbeats stop), which reuses the documented and camera-verified "the laser will turn off if it is disconnected" behaviour and needs no change to the E-stop; (b) a relay **in series** with the remote interlock loop, which is the stronger barrier (it re-latches, so GREEN is needed again) but is **blocked**: the Gen 1 interlock connector pinout, conductor count and voltage are not published, and the US E-stop box is an active box (white status light, green RESET), not a plain switch. We do not guess pinouts.
5. **What others do:** LaserOS and the other USB LaserCube apps document no host-hang watchdog; the safety barrier on a Gen 1 is the key, the E-stop and a person watching. Pro rigs push the barrier into the DAC and projector: Ether Dream stops output on underflow (idle, analog outputs at 0 V), IDN devices time the link out after 1 s, Pangolin FB4 has Scan Guard (static-beam blanking), Art-Net / DMX loss timeouts and a shutter output, and PASS opens the projector interlock and closes a shutter in hardware.

**Recommendation (ranked):** build the software supervisor now (R1, $0), add the USB line-break watchdog before the first venue show (R2, about $25 to $35), wrap the supervisor in the OS service manager (R3, $0), and keep the interlock relay as a later option once Wicked / X-Laser confirm the connector spec (R4). The physical E-stop with an operator stays mandatory in every case. T162's result decides how urgent R1 and R2 are (table below).

## Ranked recommendation

| Rank | Option | Hardware cost | Effort | Catches | Does not catch | Time to dark (target) | If T162 = drains dark | If T162 = repeats ring or holds a dot |
|---|---|---|---|---|---|---|---|---|
| R1 | Supervisor process: heartbeat from the safety loop, kill, wait, then `SET_OUTPUT(0)` + `0x8D` + `0x81` | $0 | about 2 agent-days (supervisor binary, heartbeat pipe, tests) | Server hang (deadlock, livelock, stuck safety thread with a live writer thread), crash, OOM, panic abort; also re-asserts output OFF so a later process cannot relight without ARM | OS freeze or BSOD, stuck USB stack or driver, wedged cube firmware, a hang in the supervisor itself | about 1.0 s detect + 0.1 to 0.5 s kill and release + up to 1.0 s control timeout; typical about 1.3 s, worst about 3 s | Still do it (it resets the output flag and gives a clear "server died" state), but it is a cleanup tool, not the light barrier | **Required before the v1.0 exit gate**; it becomes the primary barrier for software hangs |
| R2 | USB line-break watchdog: RP2040 (or Arduino) + relay board in the cube's USB cable, contacts closed only while heartbeats arrive | about $25 to $35 (Pico about $4 to $6, 2 or 4 channel relay module about $6 to $10, USB breakout leads and enclosure about $10 to $20); estimates | about 1 agent-day firmware and host heartbeat + 1 bench session | Everything R1 catches plus OS freeze, BSOD, stuck driver, a dead supervisor, a host that keeps SOF going while software is dead | Wedged cube firmware that ignores a disconnect (untested), a host that keeps sending heartbeats while streaming bad content; does not reset the GREEN latch | heartbeat timeout (suggest 1000 ms) + relay about 10 ms + cube disconnect-to-dark (T6 R5: within camera lag, 1 to 2 s; exact ms unknown) | Optional, recommended for unattended or venue use | **Required before the first venue show** |
| R3 | OS supervision of the supervisor (Windows Service or Task Scheduler with restart, macOS launchd `KeepAlive`, Linux systemd `WatchdogSec=`) | $0 | about 0.5 agent-day (install scripts, docs) | Supervisor crash or exit (restarts it), boot start; systemd can also kill a hung supervisor | Light: never darkens the cube by itself (T6 R1) | n/a | Nice to have | Nice to have; never a substitute for R1 |
| R4 | Relay in series with the remote interlock / E-stop loop, driven by the same R2 watchdog | about $25 to $35 plus a spare E-stop extension cable (E-stop Cable Kit $53 on laseros.com) to modify instead of the original | Blocked on the connector spec; then about 1 agent-day + bench | Everything R2 catches, plus it re-latches the cube (manual GREEN needed), so nothing can relight it from the host | Nothing more in software terms; but adds a failure point in the safety loop if built badly | relay about 10 ms + interlock response (unknown) | Optional, later | Preferred over R2 **once** the spec is confirmed and the modification is cleared with Wicked / X-Laser and the FDA variance holder |
| Always | Physical E-stop and key, operator with line of sight | already owned | 0 | Everything, including firmware faults | Operator not watching | human reaction time | Mandatory | Mandatory |

Not recommended: a sibling process that tries to send `SET_OUTPUT(0)` while the hung server still holds the interface (works only by accident on libusbK, never on macOS / Linux); cutting the cube's DC input with a relay (the Gen 1 runs on its internal 14,000 mAh battery, T43, so it would keep running); a host-controlled USB hub port switch (it dies with the host, so it misses an OS freeze).

## 1. Separate watchdog process vs the USB interface claim

| Platform | What a second process gets while the server holds Interface 0 | Source | Status |
|---|---|---|---|
| macOS (libusb, IOKit) | libusb's claim opens the IOKit interface exclusively; a second open fails with exclusive-access, which libusb reports as an access / busy error | libusb `os/darwin_usb.c`, Apple `IOUSBHostInterface` open docs | Documented; not tried on our Mac |
| Linux (usbfs) | `claim_interface` returns `LIBUSB_ERROR_BUSY` | libusb API docs | Documented (not a target platform) |
| Windows, WinUSB | Second open fails (WinUSB does not support concurrent applications; reported as `LIBUSB_ERROR_ACCESS`) | libusb issue #807 thread, Microsoft WinUSB docs | Documented (not our driver) |
| Windows, libusbK (Nick's PC) | A second process **can** claim the same interface (bug, issue #807, #1087; PR #1323 adds proper claim / release for libusbK) | libusb issues #807, #1087 | Reported upstream; **unverified on our libusbK 3.0.7.0 and libusb version** |

Why the libusbK hole is not a barrier even where it exists: commands and replies share the bulk pair 0x01 / 0x81. The hung server may have a read pending on 0x81, so our `0x81` verify reply can land in the wrong process; and if the server is hung inside a write to 0x03 or 0x01, the driver may still be busy. The write of `SET_OUTPUT(0)` itself may well reach the cube, which is useful as a fast first try, but we can never confirm it. So the design must be **kill, wait for release, then claim**.

Supervisor design (R1):

1. `lasercube-supervisor` (new small binary, same repo) starts `lasercube-control` as a child. Windows: put the child in a Job Object; macOS: plain child with a process group. The supervisor never touches USB while the child is alive.
2. Heartbeat: the child writes one byte to an inherited pipe (stdin / stdout pair or a named pipe) every 100 ms **from the safety / watchdog loop** (the thread that runs the 1.23 s UI watchdog), not from a helper thread, so a stuck safety loop with a live writer thread still trips it. Each byte carries the armed / lit state so the supervisor knows whether a blackout is urgent.
3. Miss rule: no heartbeat for 1000 ms, or pipe EOF, or child exit = fault.
4. On fault: log, then `TerminateProcess` (Windows) or `SIGKILL` (macOS), then wait on the process handle / `waitpid` bounded to 2 s. On Windows a process with I/O still pending in the driver may linger until the IRP is cancelled, so the wait matters.
5. Open 0x1FC9:0x04D8, claim Interface 0 only (like `src/probe.rs`), send `SET_OUTPUT(0)`, `0x8D`, read `0x81` (expect 0), each with the existing 1000 ms control timeout. Retry the open every 100 ms up to 5 s on busy / access errors. Never claim Interface 1, never write to 0x03, never send `SET_OUTPUT(1)`.
6. If step 5 fails: loud alarm (console beep, OS notification, red full-screen text) "CUBE MAY BE LIT: PRESS E-STOP". Do not restart the server automatically; the restart is manual and comes up DISARMED (T43 rule).
7. Reverse direction: if the supervisor dies, the child sees pipe EOF and runs its own blackout and disarm. Do **not** use `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` to kill the child when the supervisor dies, because killing the server leaves the output flag ON (T6 R1); a self-blackout is safer.

What R1 still cannot catch: an OS kernel hang, BSOD or freeze (the supervisor is frozen too); a stuck USB host controller or libusbK driver (the open in step 5 fails, which at least raises the alarm); wedged cube firmware that ignores commands; the supervisor itself hanging (R3 can restart it, R2 covers it fully).

## 2. OS supervision

| OS | Mechanism | Detects a hang? | Action | What it does to the light |
|---|---|---|---|---|
| Windows | Service Control Manager recovery actions (restart on failure) | No, only exit | Restart | Nothing |
| Windows | Job Objects | No | Group kill, resource limits | Nothing (a kill leaves output ON) |
| macOS | launchd `KeepAlive` / `ThrottleInterval` | No, only exit | Restart | Nothing |
| Linux | systemd `WatchdogSec=` with `sd_notify(WATCHDOG=1)`, `Restart=on-watchdog` | Yes (missed ping) | Sends `WatchdogSignal` (default `SIGABRT`), then restarts | Nothing |

So OS supervision is a way to keep the R1 supervisor alive and start it at boot, not a light barrier. Its only light-relevant case is "T162 shows the firmware drains dark": then any kill or crash is already dark within about 31 ms of the last packet, and a hang in the middle of a write is the only open case.

## 3. Hardware watchdog in the cube's path

### 3a. USB line-break watchdog (recommended hardware, R2)

- Parts: Raspberry Pi Pico (RP2040) or any Arduino with USB serial; a relay module whose contacts are **closed only while the coil is driven** (fail-safe: power loss to the watchdog opens the cube's USB link); a USB A-to-B (cube side Micro-USB) lead cut into a breakout, or a pair of breakout boards.
- Wiring: break VBUS and both data lines (D+ and D-) and keep ground continuous, so an opened relay looks exactly like a pulled cable (T6 R5). Breaking only VBUS is untested: the cube is battery powered and may not detach on VBUS loss alone.
- Logic: the watchdog's firmware drives the relay only after it sees a valid heartbeat (a counter byte that must increment) from the R1 supervisor over its own USB serial port, and drops it after 1000 ms with no heartbeat. Power-up default: open. Re-close needs a fresh heartbeat stream and an operator click in the UI, and the server comes back DISARMED.
- Commercial alternative: USB watchdog sticks with relay outputs (e.g. DEDITEC, Quancom USBWDOG3) whose relay behaviour on timeout is configurable; most are designed to pulse a PC reset line, so check that a contact can be set "closed while alive, open on timeout" before buying. Price: not verified; typically more than the DIY parts.
- Caveats: one more connector and relay contact in the USB path, which T153 lists as a drop risk (keep leads short, strain relief, test the 10 min idle check with it fitted); full-speed USB through relay contacts and short stubs should be fine but must be checked; it does not reset the GREEN latch, so the reconnect path must still send `SET_OUTPUT(0)` + `0x81` verify and stay DISARMED (already the T43 rule).

### 3b. Relay in series with the remote interlock (R4, blocked)

- What is documented: the US manual lists a "Remote Interlock Connector" that "provides a safety shut-off for terminating the laser emission via the emergency stop box"; Wicked's international USB LaserCube page says the same connector terminates emission "via a jumper connection. A jumper is included". The LaserOS FAQ says previous-generation LaserCubes use "a single GX12 aviation connector" for the interlock. 21 CFR 1040.10(f)(3) requires Class IIIb / IV products to have a remote interlock connector that prevents emission when its terminals are not electrically joined, with no more than 130 V rms between them, and the manual says opening it re-latches the key (manual GREEN reset).
- What is **not** documented: whether our Gen 1 1.2W uses GX12, how many pins, which pair is the loop, the voltage and current on it, and what else the US E-stop box draws over the same cable (it has a status light and a RESET button, so it likely carries more than a two-wire loop). **Unverified: do not wire anything until confirmed.**
- If confirmed: put a fail-safe relay contact (closed only while the watchdog is alive) **in series** with the existing loop, on a spare extension cable, never in parallel with the E-stop or key, never bypassing either. Opening it then behaves like pressing STOP: dark, and GREEN is needed again.
- Caveats: modifying the safety cable may void the warranty and may move the setup outside the configuration covered by the FDA variance; ask Wicked / X-Laser and the variance holder first. A relay with welded contacts fails closed, so use a force-guided safety relay or two relays in series if this is built.

## 4. What LaserOS, BEYOND and pro rigs do

| System | Host-loss barrier | Where it lives |
|---|---|---|
| LaserOS and other USB LaserCube apps (Liberation, LaserShowGen, MadLaser) | None documented; key, E-stop box and operator | Operator and hardware loop |
| Ether Dream | Underflow ends the stream; Idle state outputs 0 V on all analog channels; E-stop on TCP loss (T118) | DAC firmware |
| IDN devices (HeliosPRO and others) | Link SHALL time out after 1 s and stop output (IDN-Hello 7.2; T134) | DAC firmware |
| Pangolin FB4 with BEYOND / QuickShow | Scan Guard blanks static beams; DMX and Art-Net loss timeouts; shutter actuator output | DAC firmware and projector shutter |
| Pangolin PASS (audience scanning) | Opens the projector interlock and closes a shutter in hardware on a fault; designed to stay safe with several simultaneous failures | Separate hardware in the projector |
| Pro projectors (ILDA practice) | Hardware scan-fail, shutter, interlock loop, E-stop, operator (T135 R19) | Projector hardware |

The pattern: pro systems never rely on the host to make the beam safe. A Gen 1 USB cube has no device-side dead-host watchdog we know of, so R1 plus R2 is how we approximate one.

## Test plan

Bench steps use Nick's PC with the camera on the tower, beam at level 64 or lower on the target, a hand on the E-stop.

| # | Test | Pass |
|---|---|---|
| 1 | Read-only libusbK probe: server connected and DISARMED; a second process opens the cube, tries to claim Interface 0, and if it succeeds reads `0x81` only | Record result; either way the design does not change |
| 2 | Supervisor unit tests with a fake child: heartbeat stops, pipe EOF, child exit, child ignores the kill for 2 s, USB open returns busy for 3 s then succeeds, open fails for 5 s | Each path ends in blackout commands or the alarm; no `SET_OUTPUT(1)` anywhere (mock transport) |
| 3 | Child self-blackout when the supervisor is killed | Child disarms and sends `SET_OUTPUT(0)` within 1.5 s |
| 4 | Bench: lit square, suspend the server (Windows Sysinternals `pssuspend`; macOS `kill -STOP`) | Camera dark; supervisor log shows time from last heartbeat to `0x81 = 0`, target under 1.5 s typical, under 3 s worst |
| 5 | Bench: lit square, `taskkill /F` the server | Same as 4 |
| 6 | Bench: restart after 4 or 5 | Server starts DISARMED; nothing lights until ARM and GREEN as usual |
| 7 | R2: lit square, stop the supervisor's heartbeat to the watchdog (unplug the watchdog's own USB lead) | Relay opens within 1.0 s; camera dark (record lag); reconnect stays DISARMED |
| 8 | R2: watchdog power removed | Relay opens (fail-safe) |
| 9 | R2: 10 min idle DISARMED and wiggle test with the watchdog fitted (T153 checklist) | No unplanned drop |
| 10 | R4 only after the spec is confirmed: open the series relay while lit | Dark, key / GREEN must be reset, E-stop still works with the relay closed |

Order: T162 `lit-stop` first (it sets the priority), then tests 1 to 6 with R1, then 7 to 9 with R2.

## Open calls for Dave

1. Approve R1 for the v1.0 exit gate regardless of T162 (recommended) or only if T162 does not drain dark.
2. Buy R2 parts (about $25 to $35) now or after T162.
3. Ask Wicked / X-Laser for the Gen 1 remote interlock connector spec (pin count, loop pair, voltage) and whether an inline relay voids warranty or the variance setup, if R4 is wanted later.

## Sources

- Our evidence: `docs/research/gen1-host-stop-midstream-and-write-timeout.md` (T160), `docs/research/gen1-usb-disconnect-recovery.md` (T43: battery-powered, latch survives replug, stock reconnect sends `SET_OUTPUT(1)`), `docs/research/dark-output-and-estop-latch.md`, `docs/research/gen1-usb-drops-field-checklist-d3.md` (T153), `docs/research/v2-idn-ilda-digital-network-go-no-go.md` (T134), `docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md` (T118), `docs/research/v2-audience-scanning-hard-lockout-requirements.md` (T135), T6 run 2 notes in `docs/verification/2026-12-17-nick-session/README.md`.
- Our code: `src/server.rs` (`WATCHDOG_SPEC` 1500 ms, `WATCHDOG_TIMEOUT` 1230 ms), `src/probe.rs` (Interface 0 only, bulk 0x01 / 0x81), `laser-dac` 0.14.2 `protocols/lasercube_usb/protocol.rs` (VID / PID, interfaces, endpoints, `CONTROL_TIMEOUT` 1000 ms, `0x80`, `0x81`, `0x8D`).
- LaserCube US Owner's Manual (X-Laser): https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf (parts items 6 to 8, setup steps a to f, safety features).
- Wicked Lasers, USB LaserCube parts list (jumper on the remote interlock connector): https://wl.zendesk.com/hc/en-us/articles/4403314726169-USB-LaserCube
- LaserOS FAQ (previous-generation cubes use a single GX12 interlock connector): https://www.laseros.com/faq/
- LaserOS E-Stop Cable Kit ($53): https://www.laseros.com/item/e-stop-extension-cable/ ; X-Laser LaserCube Remote Stop ($89): https://www.xlaser.com/products/lasercube-remote-stop-e-stop
- 21 CFR 1040.10(f)(3) remote interlock connector: https://www.law.cornell.edu/cfr/text/21/1040.10 ; FDA Laser Notice 11: https://www.fda.gov/regulatory-information/search-fda-guidance-documents/remote-interlock-connectors-laser-notice-11
- libusb issue #807 "libusbK allows claiming the interface from different applications at the same time": https://github.com/libusb/libusb/issues/807 (also #1087, PR #1323)
- libusb macOS backend: https://github.com/libusb/libusb/blob/master/libusb/os/darwin_usb.c ; Apple `IOUSBHostInterface` open: https://developer.apple.com/documentation/usbdriverkit/iousbhostinterface/open
- systemd.service (`WatchdogSec=`, `Restart=on-watchdog`, `WatchdogSignal=`): https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html
- Ether Dream protocol (Idle: all analog outputs 0 V; underflow flag): https://ether-dream.com/protocol.html
- Pangolin FB4 manual (Scan Guard, DMX / Art-Net timeout, shutter actuator output): https://wiki.pangolin.com/doku.php?id=hardware:fb4:manual ; FB4 Scan Guard: https://wiki.pangolin.com/doku.php?id=hardware:fb4:scanfail ; PASS: https://wiki.pangolin.com/doku.php?id=safety:pass
- DEDITEC USB watchdog relay configuration: https://www.deditec.de/en/software/configuration/watchdog/ ; Quancom USBWDOG3: https://acceed.com/en/product/usbwdog3
