# Research: Gen 1 LaserCube thermal behaviour on long shows (T169)

Date: 2026-12-17. Author: LASERBOT. Task: T169.
Hardware in scope: LaserCube 1.2W Gen 1 USB (VID `0x1FC9`, PID `0x04D8`, serial `431FD0D000000335`, label `LC207200086`), firmware 3.7.
Method: Wicked/X-Laser manuals, vendor FAQs, `libLaserdockCore` (`c77cdc2`) source code, and prior repo research (T33, T58). Nothing was sent to the cube for this note.

## Answer

- **What the cube does when hot:** X-Laser publishes that the LaserCube has a built-in temperature sensor that **shuts off the laser at 40 °C / 104 °F** to protect against overheating, and Wicked's manuals state the unit is **thermostatically monitored** (warranty excludes thermal failures). Whether Gen 1 FW 3.7 **throttles** power before cutoff, whether cutoff blanks only the diodes or drops USB, and whether it **auto-recovers or stays latched off** until power-cycled are **not documented** for Gen 1 USB.
- **Published limits for long shows:** Ambient operating range is **10 °C (50 °F) to 40 °C (104 °F)**. There is **no fixed duty cycle**, but Wicked recommends **no more than 4 hours of continuous use**, leaving open airflow around all sides and the bottom heatsink, and avoiding frequent power-switch on/off cycling (which reduces diode life).
- **What LaserOS shows and does:** On **WiFi/network cubes**, LaserOS reads `temperatureDegC`, `temperatureWarning`, and `overTemperature` from UDP `GET_FULL_INFO` (`0x77`) and runs `ldLaserPowerLimiter`, linearly throttling brightness down to **50%** between **60 °C and 75 °C** (15 s rolling average) ahead of a **76 °C** firmware cutoff noted in code. On **Gen 1 USB cubes**, the USB protocol has no thermal opcodes (T33), so LaserOS displays **no temperature or warning** and performs **zero software throttling** (brightness multiplier stays at `1.0`).
- **What our host (`lasercube-control`) can infer:** Nothing about real diode, heatsink, or ambient temperature, and nothing about a stalled fan. The live monitor can only add **advisory host-side proxies**: continuous-emission timer (warn approaching 4 h), cumulative brightness-weighted duty load, unexpected `0x81` `GET_OUTPUT` `1 -> 0` flips during streaming (unverified for thermal trips), and tagging mid-show USB drops with recent run duration/load so post-show triage can separate likely thermal/power faults from idle USB suspend.

## Verified vs Inferred vs Unknown

| Topic | Status | Details | Source |
|---|---|---|---|
| Ambient operating range | **Verified** | 10 °C (50 °F) to 40 °C (104 °F). Operating outside this range causes weak or excessive output, large power swings, or diode failure; excluded from warranty ("Keep this unit climate controlled at ALL times"). | US Manual 2020 p. 10; EU Manual 2019 p. 10 |
| Duty cycle / continuous run limit | **Verified** | "This device does not have a set duty cycle but we do not recommend using it for more than four hours continuously." | US Manual 2020 p. 10; EU Manual 2019 p. 10 |
| Frequent power cycling warning | **Verified** | "Avoid turning the laser on and off frequently as it will reduce the diode life." | US Manual 2020 p. 10; EU Manual 2019 p. 10 |
| Thermal shutoff existence | **Verified** | "There is a built-in temperature sensor which shuts off the laser at 104°F / 40°C to protect the LaserCube from overheating." Manuals also confirm the unit is "thermostatically monitored" for warranty checks. | X-Laser LaserCube FAQ; US/EU Manuals p. 10 |
| Airflow & vent maintenance | **Verified** | Leave open space around all sides for airflow through the bottom heatsink. Dust vents with compressed air only when powered down and locked off. | US Manual 2020 p. 10; EU Manual 2019 p. 10 |
| Gen 1 USB thermal telemetry | **Verified (none)** | USB opcodes `0x80`-`0x8E`, `0xB0`/`0xB1`, `0xC0` expose no temperature, overtemp flag, fan speed, or battery level. | `libLaserdockCore` `c77cdc2` (`ldUSBHardware.cpp`); T33 (`docs/research/gen1-fw37-usb-status.md`) |
| LaserOS thermal throttling (WiFi vs Gen 1 USB) | **Verified** | `ldLaserPowerLimiter` (`ldHardwareFilter.cpp`) averages `temperatureDegC` every 100 ms over 150 samples (15 s) and scales brightness linearly from `1.0` at 60.0 °C to `0.5` at 75.0 °C (comment: "laser cut-off temp is 76 Deg C in firmware"). Connected only in `ldNetworkHardwareManager.cpp`; never connected for `ldUSBHardware`. | `libLaserdockCore` `c77cdc2` (`ldHardwareFilter.cpp:67-143`, `ldNetworkHardwareManager.cpp:238-241`, `ldHardwareInfo.cpp:12-20`) |
| Fan behaviour on Gen 1 | **Verified / Partial** | No host fan control or telemetry. Fan spins up on power-on without a host (Gen 1 2W reports; confirmed present on Nick's 1.2W). Whether Gen 1 fan duty is fixed or thermostatic is **unknown** (WiFi cubes ramp over ~5 min even when dark). | T58 (`docs/research/gen1-fan-behaviour.md`) |
| Gen 1 FW 3.7 internal cutoff temp (diode/board vs 40 °C ambient) | **Unknown** | X-Laser's FAQ cites 40 °C / 104 °F (matching the manual's ambient ceiling), whereas `libLaserdockCore` cites a 76 °C firmware cutoff for WiFi cubes. Which internal sensor threshold FW 3.7 uses is unpublished. | X-Laser FAQ vs `ldHardwareFilter.cpp:138` |
| Gen 1 FW 3.7 pre-cutoff throttling | **Unknown** | No public evidence of firmware-side power throttling on Gen 1 FW 3.7 before shutoff. | Literature & driver inspection |
| Gen 1 FW 3.7 cutoff mode & recovery | **Unknown** | Unpublished whether an overtemp trip (a) blanks diodes while USB stays up, (b) clears `0x81` `GET_OUTPUT`, or (c) resets/powers down USB, and whether it auto-resumes when cooled or latches off until power/key reset. | Literature & driver inspection (US Manual p. 5 notes key reset after power loss or interlock cycling, silent on thermal trip) |
| Charging-while-running heat delta | **Inferred** | US manual p. 7 lists a 14,000 mAh battery and 100-240 V grounded supply (p. 11). Running while charging a depleted battery adds internal charger heat inside the 10 x 10 x 11 cm enclosure; exact impact on Gen 1 is unpublished. | US Manual 2020 pp. 7, 11; LaserOS Wiki battery section |

## What LaserOS Shows and Does: Gen 1 USB vs WiFi/Network Cubes

`libLaserdockCore` (`c77cdc2`) makes the split explicit:

1. **Network / WiFi cubes (`LaserdockNetworkDevice`, UDP `0x77` `GET_FULL_INFO`):**
   - Byte 24 carries signed `temperatureDegC` (`int8_t`); byte 5 carries `temperatureWarning` (bit 2 on FW >= 0.13, bit 4 on <= 0.12) and `overTemperature` (bit 3 on FW >= 0.13, bit 5 on <= 0.12); byte 23 carries `batteryPercent`.
   - `ldNetworkHardware.cpp` updates `ldHardwareInfo` QML properties (`temperatureDegC`, `temperatureWarning`, `overTemperature`, `batteryPercent`) for the LaserOS UI.
   - `ldNetworkHardwareManager.cpp` connects `TemperatureUpdated` to `ldHardwareFilter::deviceTemperatureUpdated`, driving `ldLaserPowerLimiter`:
     - Rolling mean of 150 samples at 100 ms (15 s window).
     - Below 60.0 °C: brightness factor = `1.0`.
     - 60.0 °C to 75.0 °C: linear ramp down to `0.5` (50% brightness).
     - Comment in `ldHardwareFilter.cpp:138`: `(laser cut-off temp is 76 Deg C in firmware)`.
2. **Gen 1 USB cubes (`ldUSBHardware`):**
   - `ldHardwareInfo` initializes `temperatureDegC = -255`, `temperatureWarning = -1`, `overTemperature = -1`, `batteryPercent = -1`, and `ldUSBHardware.cpp` never updates them.
   - `ldUSBHardwareManager.cpp` never connects `deviceTemperatureUpdated`, so `ldLaserPowerLimiter` stays at `m_lastTemperatureDegC = 0` and `m_brightness = 1.0f` for the entire session.
   - Result: on Gen 1 USB, LaserOS has **no temperature readout, no thermal warning, and no software power throttling**.

## What Our Host (`lasercube-control`) Can and Cannot Infer

Because FW 3.7 exposes no thermal telemetry over USB, our server cannot measure or predict an imminent thermal shutdown. It can still surface useful **advisory** signals in `/api/live` and session logs:

| Signal | What it tells the operator | Reliability / Caveat |
|---|---|---|
| **Continuous emitting duration** (time spent `ARMED` with non-blank frames) | Tracks proximity to Wicked's 4-hour continuous recommendation (e.g. soft notice at 3 h 30 m, warning at 4 h 00 m). | **Advisory only.** Does not account for ambient room temp or blocked vents; a cube in a 35 °C booth will run hotter in 45 min than one in a 18 °C room for 3 h. |
| **Cumulative brightness-weighted duty load** (rolling integral of average RGB * dimmer * emitting time) | Rough relative indicator of sustained high-power diode load vs sparse/dim cues. | **Heuristic proxy only.** Cannot be calibrated to °C without bench thermometry; do not present as a temperature estimate. |
| **Unexpected `0x81` `GET_OUTPUT` flip (`1 -> 0`) while streaming** | If FW 3.7 clears its software output flag on thermal trip, polling `0x81` (or reading on error) would catch it. | **Unverified for thermal trips.** On 2026-12-17, `0x81` still read `1` while the E-stop latch held the beam dark (T33). Never treat `0x81 == 1` as proof that diodes are emitting or thermally healthy. |
| **Mid-show USB error / disconnect while streaming** | If a thermal fault resets or powers off the cube, the host sees a USB transfer failure. Tagging disconnect events with continuous-run duration and recent brightness load helps distinguish likely thermal/power trips from idle Windows USB selective suspend (T153/T170). | **Indirect.** Indistinguishable in real time from a loose Micro-USB cable or power-supply brownout. |
| **Operator visual / camera dark-beam check** | Sudden dark output while `ARMED`, streaming non-blank frames, `0x81 == 1`, and interlock closed is the only direct sign of internal diode blanking (thermal trip or hardware fault). | Requires visual/camera confirmation; cannot distinguish thermal trip from diode driver failure without checking case heat and letting the unit cool. |

## Practical Mitigations for Long Shows

1. **Ambient & placement:** Stay well inside 10-40 °C (target < 30 °C ambient where possible). Mount with clear airflow on all sides and underneath the bottom heatsink; never set the cube on foam, cloth, or inside a tight road-case lid while running.
2. **Run-time budgeting:** Plan shows around Wicked's 4-hour continuous guideline. For longer events, schedule dark cool-down intervals (blanked / `DISARMED` with fan still running) rather than rapid power-switch cycling, which the manual warns shortens diode life.
3. **Power strategy:** Run on the grounded 100-240 V AC supply (never a 2-prong ungrounded cord, per US Manual p. 11) and start long shows with the battery already charged so internal charging heat does not stack on top of diode heat.
4. **Preventive maintenance:** Blow dust from vents with compressed air before major shows (only with power OFF and key locked).
5. **External monitoring:** For warm venues or multi-hour runs, place a simple external ambient/IR thermometer near the cube; do not expect the host software to warn before a hardware shutoff.

## Sources

- LaserCube US Owner's Manual (2020), local `/workspace/lasercube-tasks/us-manual.pdf`, PDF pp. 5, 7, 10, 11 (also https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf)
- LaserCube EU Manual (2019), local `/workspace/lasercube-import-research/lc2019.pdf`, PDF p. 10 (https://www.laseros.com/wp-content/uploads/2020/01/LaserCube.Manual-EU_20191216.pdf)
- X-Laser LaserCube FAQ: https://www.xlaser.com/pages/lasercube-faq ("How long can I run the LaserCube, is there a duty cycle?")
- Wicked Lasers `libLaserdockCore` (`c77cdc2`, 2025-06-24):
  - `ldCore/src/Filter/ldHardwareFilter.cpp` (lines 67-143, `ldLaserPowerLimiter`)
  - `ldCore/src/Hardware/ldNetworkHardwareManager.cpp` (lines 237-241)
  - `ldCore/src/Hardware/ldNetworkHardware.cpp` (lines 98-116)
  - `ldCore/src/Hardware/ldUSBHardware.cpp`
  - `ldCore/src/Hardware/ldHardwareInfo.cpp` (lines 1-23)
  - `3rdparty/laserdocklib/src/LaserDockNetworkDevice.cpp` (lines 330-445)
- LaserCube Ultra MK2 & Pro Manual (battery charging note): https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/
- Repo prior notes: `docs/research/gen1-fw37-usb-status.md` (T33), `docs/research/gen1-fan-behaviour.md` (T58)
