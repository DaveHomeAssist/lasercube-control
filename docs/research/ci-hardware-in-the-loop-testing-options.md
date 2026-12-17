# Research: Hardware-in-the-loop (HIL) testing without Nick (T191)

Date: 2026-12-17. Author: LASERBOT. Task: T191 (CI / bench hardware-in-the-loop options, costs, and safety-claim coverage).
Code read: `src/usb_output.rs`, `src/dac_router.rs`, `src/supervisor.rs`, `tests/usb_recovery.rs`, `tests/supervisor.rs`, `vendor/laser-dac/PATCHES.md`.

## Answer (Ranked Recommendation & Staged Spend Plan)

No single sub-$500 tool replaces a real Gen 1 USB cube for optical or firmware-bug verification, and an unattended Class 4 laser should **never** emit automatically in CI. The highest-value path is a **staged hybrid**:

1. **Stage 1 ($0, ~1 to 2 agent-days, do now): Captured Gen 1 USB replay + Linux `dummy_hcd` / FunctionFS gadget emulator (or ~$15-$25 Raspberry Pi Zero 2 W / RP2040 gadget on Mickey).**
   - Capture one short USBPcap/Wireshark trace during Nick's next bench session (connect, `0x80 0x00`, `0x81` read-back, `0x82` rate, `0x8D` clear, sample writes, unplug) to lock wire-byte fixtures in CI.
   - Emulate a real USB Full-Speed `0x1fc9:0x04d8` Gen 1 device via `dummy_hcd` (Linux CI) or a cheap Pi/RP2040 gadget plugged into Mickey so tests exercise the **real** `rusb` / `libusb` / `vendor/laser-dac` `Stream::open` path, Interface 0/1 claims, T159 write timeouts (real USB NAKs), short writes, and T165 supervisor kill-then-blank handoff.
2. **Stage 2 (~$225-$270, best hardware buy if Dave wants one lab tool): Great Scott Gadgets Cynthion.**
   - Beats passive-only analysers (Beagle USB 12 at $495, Beagle USB 480 at $1,295) because it does **both** non-intrusive wire capture (**Packetry**) when inline with Nick's cube **and** real cross-OS USB device emulation (**Facedancer**) on macOS (Mickey) and Windows (including real bus SUSPEND/RESUME testing for T155/T170) with zero Class 4 laser hazard.
3. **Stage 3 (Only if Dave wants independent attended bench access to real FW 3.7 + optics): Used Gen 1 USB LaserCube (~$600-$1,200 est., discontinued new).**
   - **Critical warning:** Do **not** buy a new **LaserCube 1.2 W WiFi ($1,499)** expecting to test Gen 1 USB. WiFi cubes speak UDP `0x77` (T130), not the Gen 1 Micro-USB FW 3.7 protocol.
4. **Helios USB DAC (EUR 99 / ~$105-$115): Wrong tool for Gen 1 v1.0 safety HIL.**
   - Buy Helios only when validating v2.0 **T126** (multi-DAC Helios backend). Its USB protocol is completely different from Gen 1 LaserCube, and it has no laser, galvos, or E-stop of its own.

---

## 1. What `lasercube-control` Already Verifies Offline ($0 Today)

Before buying hardware, note what `cargo test` already covers without USB:
- `tests/usb_recovery.rs` (`FakeCubeState` implementing `LaserCubeTransport`): simulates FW 3.7 booting with `output_enabled = true` and 30 kpps, verifies `SET_OUTPUT(0)` + `0x81` read-back on connect/disarm, `CLEAR_RINGBUFFER`, unplug/write faults, and reconnect staying disarmed.
- `tests/supervisor.rs`: runs the real compiled `lasercube-control` binary under `serve --supervised` against a fake `CubeControl`/`CubeOpener`, verifying heartbeat loss -> `SIGKILL`/`TerminateProcess` -> USB claim -> dark within 1.5 s.
- `tests/dac_router.rs` & `tests/multi_dac_fault_isolation.rs`: verifies `BlackoutPlane` fan-out and fault isolation across multiple DACs.

**Gap that fake Rust traits cannot close:** Real `rusb`/`libusb`/OS-driver behaviour (macOS `IOUSBHostInterface`, Windows `libusbK`/WinUSB, Linux `usbfs`), real USB descriptor & Interface 0/1 alt-setting claims, kernel bulk-write timeouts on USB NAK stalls (T159 `vendor/laser-dac` patch), Windows selective suspend (T155/T170), real FW 3.7 firmware state (T162 lit-stop), and physical galvo/optical/interlock behaviour.

---

## 2. Option Comparison & Verified Pricing (as of Dec 2026)

| Option | Approx. Cost (Status) | Runs on CI / Mickey? | Setup Effort | Key Catch |
| --- | --- | --- | --- | --- |
| **1a. USBPcap/Wireshark trace + Rust replay** | **$0** (Verified, OSS) | Any CI runner & Mickey | ~0.5 agent-day | Still mocks above `rusb`; needs 1 short capture from Nick's cube |
| **1b. Real USB gadget emulator** (Linux `dummy_hcd` or Pi Zero 2 W / RP2040 gadget) | **$0** (Linux) / **~$15-$25** (Pi/Pico est.) | Linux CI (`dummy_hcd`) or plugged into Mickey/Win | ~1.5-2 agent-days | Exercises real `rusb` + OS USB stack; still emulates our model of FW 3.7, not real firmware |
| **2. Great Scott Gadgets Cynthion** (Analyser + Facedancer emulator) | **$225-$270** (Verified: $225 Hacker Warehouse; $270 Lab401) | Plugged into Mickey or Windows bench PC | ~1-2 agent-days | Best dual-purpose tool (wire sniff + cross-OS device emulation); needs Nick's cube inline for live capture |
| **2b. Total Phase Beagle USB 12 / USB 480** (Passive analyser only) | **$495** (USB 12) / **$1,295** (USB 480) (Verified, Total Phase) | Inline tap only (requires real cube) | Low | Passive only (cannot emulate a cube without Nick); Gen 1 is Full Speed 12 Mbps so USB 480 is unnecessary |
| **3. Helios USB DAC** (Bitlasers) | **EUR 99 (~$105-$115)** (Verified, Bitlasers shop) | Mickey / self-hosted CI | ~0.5 agent-day | **Different protocol** from Gen 1 LaserCube; tests T126 (v2.0 Helios), not v1.0 Gen 1 safety |
| **4. Spare Gen 1 USB LaserCube** (1 W / 1.2 W / 2 W Micro-USB, FW 3.7) | **~$600-$1,200 used (Est.)**; discontinued new (new 1.2 W WiFi is **$1,499** at LaserOS / **$1,697.95** at DJDeals) | **Attended bench only** (Class 4!) | Low | Must be **Gen 1 USB** (not WiFi UDP); Class 4 cannot emit unattended in CI |

---

## 3. Safety-Claim Verification Matrix

Legend: **Yes** = verifies automatically; **Host-only** = verifies host software + real `rusb`/OS USB stack against our FW model (not real Wicked firmware); **No** = cannot verify.

| Safety Claim / Task | Existing Trait Mocks ($0) | 1a. Trace Replay ($0) | 1b. USB Gadget / 2. Cynthion Facedancer ($0-$270) | 2b. Passive Analyser Only ($495+) | 3. Helios DAC (~$110) | 4. Spare Gen 1 USB Cube (~$600-$1,200 used) |
| --- | --- | --- | --- | --- | --- | --- |
| `SafetyFilter` keep-in/keep-out/dwell/hot-spot (T128, T139, T188) | **Yes** | **Yes** | **Yes** | No | **Yes** (Helios path) | **Yes** (attended) |
| Wire-byte correctness (`0x80`, `0x81`, `0x82`, `0x8D`, 8-byte points) | Partial | **Yes** | **Yes** | **Yes** (on real cube) | **No** | **Yes** |
| Real `rusb` / `vendor/laser-dac` Interface 0+1 claim & release | **No** | **No** | **Yes** | Passive only | Different descriptors | **Yes** |
| T159 write-timeout on USB NAK stall & short-write fault | Trait-only | Trait-only | **Yes** (real `rusb` NAK) | Observes only | **No** | Partial (hard to force NAK) |
| T165 `serve --supervised` kill -> OS releases USB -> supervisor blanks | Fake opener | Fake opener | **Yes** (real OS USB release!) | Observes only | **No** | **Yes** |
| T155 keep-alive vs Windows USB selective suspend (T170) | **No** | **No** | **Yes** (on Windows + Cynthion/gadget) | **Yes** (proves SUSPEND) | **No** | **Yes** (on Windows) |
| T162 Gen 1 FW 3.7 lit-stop behaviour (does cube self-blank or hold dot?) | **No** | **No** | **No** (depends on real FW) | Observes on real cube | **No** | **Yes** (only real FW) |
| T173 webcam blanking/colour shift & T187 galvo ILDA settling | **No** | **No** | **No** | **No** | **No** (no galvos/laser) | **Yes** (attended + cam) |
| Physical Class 4 emission, key switch, E-stop / interlock loop | **No** | **No** | **No** | **No** | **No** | **Yes** (attended only) |
| v2.0 T126 Helios multi-DAC connect/blackout/unplug | Fake trait | **No** | **No** (unless emulated) | Passive only | **Yes** | **No** |

---

## 4. Practical Details for the Recommended Stages

1. **Zero-dollar USBPcap capture from Nick's PC (15 minutes during the next bundled session):**
   - Install Wireshark + USBPcap (already standard on Windows) or run `USBPcapCMD.exe` on the root hub hosting `VID 0x1fc9 / PID 0x04d8`.
   - Record one 30 s capture covering: connect (disarmed), `SET_OUTPUT(0)` + `0x81` read-back, `0x82` 25 kpps set, 1 s blanked frame stream, `CLEAR_RINGBUFFER`, and unplug. (Zero laser emission needed!)
   - Export packet payloads as a compact JSON fixture under `tests/fixtures/gen1_usb_capture.json` for deterministic CI replay.
2. **Real-USB CI without hardware (`dummy_hcd` / Pi gadget / Cynthion Facedancer):**
   - Because `vendor/laser-dac` opens the concrete `rusb` handle by `VID 0x1fc9 / PID 0x04d8` and claims Interface 0 + Interface 1 (alt-setting 1), a USB gadget or Facedancer script implementing those exact descriptors lets `lasercube-control --allow-usb` run **completely unmodified** against a controllable fake cube!
   - Even better, it can deliberately stall `EP 0x03` (NAKing forever) to prove T159's bounded write timeout triggers `DISARMED` + `SET_OUTPUT(0)` on real `libusb`, and can run the real `serve --supervised` kill-and-blank test (T165) against real OS USB handle teardown on macOS (Mickey) and Windows.
3. **Why NOT to automate Class 4 emission in CI:**
   - Even if Dave buys a spare Gen 1 USB cube, unattended CI runs must never arm or emit a Class 4 laser. Any automated test touching a real cube should run with **key OFF / physical beam block closed** (testing USB enumeration, `0x80 0x00`, `0x81` read-back, `0x82`, `0x8D`, and T165 dark-keeper) unless an operator is physically present with an E-stop and opaque beam trap.

---

## Open Calls for Dave

1. **Approve Stage 1 ($0):** Queue a 15-minute dark-only USBPcap capture on Nick's PC during the next bundled session + a real-USB gadget emulator (`dummy_hcd` on Linux CI or ~$20 RP2040/Pi Zero 2 W gadget on Mickey) to test `rusb`, T159 NAK timeouts, and T165 supervisor handoff automatically.
2. **Hardware spend (optional):** Decide whether to buy a **Cynthion (~$225-$270)** for Mickey/Windows USB capture + Facedancer emulation, a **Helios (~$110)** later when T126 starts, or watch for a **used Gen 1 USB** (not WiFi) cube for attended optical/FW bench work without waiting on Nick.

## Sources

- Bitlasers, Helios Laser DAC product page (EUR 99.00): https://bitlasers.com/shop/helios-laser-dac/
- Great Scott Gadgets, Cynthion product page (Packetry + Facedancer): https://www.greatscottgadgets.com/cynthion/
- Cynthion retail pricing: Hacker Warehouse ($225.00): https://hackerwarehouse.com/product/cynthion/ ; Lab401 ($270.00): https://lab401.com/collections/development-tools/products/cynthion
- Total Phase, Beagle USB 12 Protocol Analyzer ($495): https://www.totalphase.com/products/beagle-usb12/
- Total Phase, Beagle USB 480 Protocol Analyzer ($1,295): https://totalphase.com/products/beagle-usb480/
- Wicked Lasers / LaserOS current 1.2 W WiFi pricing ($1,499): https://www.laseros.com/us/lasercube-models/ ; DJDeals ($1,697.95): https://djdeals.com/wicked-lasers-lasercube-1-2w-wifi-laser/
- Repo code: `src/usb_output.rs`, `src/supervisor.rs`, `tests/usb_recovery.rs`, `tests/supervisor.rs`, `vendor/laser-dac/PATCHES.md`.
