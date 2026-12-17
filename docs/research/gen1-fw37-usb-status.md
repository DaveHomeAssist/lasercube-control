# Research: Gen 1 firmware 3.7 USB status for interlock, E-stop latch and temperature (T33)

Date: 2026-12-17. Author: LASERBOT. Task: T33.
Hardware in scope: LaserCube 1.2W Gen 1 USB (VID `0x1FC9`, PID `0x04D8`, product string `"Laserdock."`), firmware 3.7.
Method: literature and source code only. Nothing was sent to the cube for this note.

## Answer

**No.** No public source documents any USB command on the Gen 1 that reports interlock state, the E-stop latch, key state or temperature. The WiFi models (LaserCube WiFi, Ultra MK2, Pro) report all of interlock, temperature warning, over-temperature, battery and temperature in one command, `GET_FULL_INFO` (`0x77`), which exists only in their UDP protocol. None of the Gen 1 USB drivers, including Wicked's own LaserOS engine, sends `0x77` or reads any safety or thermal status over USB.

This is a negative finding from documentation, not a measurement. An undocumented opcode could still exist in firmware 3.7. Because T33 is literature only, no opcode scan was done, and none is proposed here.

## What the Gen 1 USB protocol exposes

All Gen 1 commands are bulk transfers on Interface 0: request on `0x01` OUT, 64-byte reply on `0x81` IN. The reply is `[opcode, status, payload...]`, with `status = 0` meaning OK. The same opcode set appears in every open Gen 1 driver checked.

| Opcode | Name | Direction | Reply payload | Reports interlock, E-stop, key or temperature? |
|---|---|---|---|---|
| `0x80` | SET_OUTPUT | set, 1 byte 0/1 | none | No |
| `0x81` | GET_OUTPUT | get | 1 byte | **No.** Software output flag only. It read `1` while the unit was latched and dark on 2026-12-17 |
| `0x82` | SET_DAC_RATE | set, uint32 | none | No |
| `0x83` | GET_DAC_RATE | get | uint32 | No |
| `0x84` | GET_MAX_DAC_RATE | get | uint32 | No |
| `0x85` | GET_SAMPLE_ELEMENT_COUNT | get | uint32 | No |
| `0x86` | GET_ISO_PACKET_SAMPLE_COUNT | get | uint32 | No |
| `0x87` | GET_MIN_DAC_VALUE | get | uint32 | No |
| `0x88` | GET_MAX_DAC_VALUE | get | uint32 | No |
| `0x89` | GET_RINGBUFFER_SAMPLE_COUNT | get | uint32 | No (capacity, 768 on our unit) |
| `0x8A` | GET_RINGBUFFER_EMPTY_SAMPLE_COUNT | get | uint32 | No |
| `0x8B` | GET_VERSION_MAJOR | get | uint32 | No (firmware version only: 3) |
| `0x8C` | GET_VERSION_MINOR | get | uint32 | No (firmware version only: 7) |
| `0x8D` | CLEAR_RINGBUFFER | set | none | No |
| `0x8E` | GET_BULK_PACKET_SAMPLE_COUNT | get | uint32 | No |
| `0xB0` / `0xB1` | SECURITY_REQUEST / SECURITY_RESPONSE | ATSHA204 challenge / reply | chip MAC | No (genuineness check only) |
| `0xC0` | RUNNER_MODE (sub `0x01` enable, `0x08` load, `0x09` run) | set | none | No |

Sources for the table: `laserdocklib/lib/src/LaserdockDevice.cpp` (archived Wicked library), `libLaserdockCore/3rdparty/laserdocklib/src/LaserdockDevice.cpp` and `LaserdockAndroidUSBDevice.cpp`, `libLaserdockCore/ldCore/src/Hardware/ldUSBHardware.cpp` (`0xB0`/`0xB1`), `laser-dac-rs/src/protocols/lasercube_usb/protocol.rs`, `libera-laser/src/lasercubeusb/LaserCubeUsbController.cpp`, `dlernstrom/laserdock_python`, `spookyvision/lasercube-rs`, `redaphid/clasp-laser-cube`. Our own read-only probe (`docs/verification/lasercube-control-probe-12-17.md`) read `0x81` and `0x83` to `0x8E` on firmware 3.7 and found no other registers in use.

Wicked's LaserOS engine reads nothing else from a USB cube. `ldUSBHardware.cpp` fills `ldHardwareInfo` with serial, firmware major and minor, DAC rate, buffer size and the model name `"USB LaserCube"`. `ldUSBHardwareManager.cpp` uses `get_output` (`0x81`) as its only liveness ping.

## What the WiFi models expose

Network cubes answer `GET_FULL_INFO` (`0x77`) on UDP port 45457 with a 64-byte packet. Wicked's own spec (`UDP DAC Streaming Protocol Specification`, v1.1, 2026-10-10, for WiFiCube, Ultra MK2 and Pro) lists the command set `0x77`, `0x78`, `0x80`, `0x82`, `0x8A`, `0x8D`, `0xA0`, `0xB0`, `0xB1`, and says opcodes not listed are reserved and answered with FAIL.

| Status field | WiFi `0x77` location | Gen 1 USB equivalent |
|---|---|---|
| Firmware version | bytes 3 (major), 4 (minor) | `0x8B`, `0x8C` |
| Output enabled | byte 5, bit 0 | `0x81` |
| **Interlock** | byte 5, bit 1 (firmware 0.13 and later; bit 3 on 0.12 and earlier) | **None documented** |
| **Temperature warning** | byte 5, bit 2 (bit 4 on 0.12 and earlier) | **None documented** |
| **Over-temperature fault** | byte 5, bit 3 (bit 5 on 0.12 and earlier) | **None documented** |
| Packet errors | byte 5, bits 4 to 7 (firmware 0.13 and later) | None |
| DAC min / max value | bytes 6 to 7, 8 to 9 | `0x87`, `0x88` |
| Current / max ILDA rate | bytes 10 to 13, 14 to 17 | `0x83`, `0x84` |
| Sample element count | byte 18 | `0x85` |
| Ring free / capacity | bytes 19 to 20, 21 to 22 | `0x8A`, `0x89` |
| Battery percent (255 = charging) | byte 23 | None documented (the Gen 1 has a charge LED on the case, US manual p. 5) |
| **Temperature in C (int8)** | byte 24 | **None documented** |
| Connection mode, ID, IP, model | bytes 25 to 63 | Not applicable (USB descriptors) |

Sources: `libLaserdockCore/3rdparty/laserdocklib/src/LaserDockNetworkDevice.cpp` (`handleFullInfoPkt`), `laser-dac-rs/src/protocols/lasercube_network/status.rs`, `libera-laser/include/libera/lasercubenet/LaserCubeNetStatus.hpp`, Wicked UDP spec section 4.3. Only `ldNetworkHardware.cpp` connects interlock, temperature and battery signals into `ldHardwareInfo`. Those fields start at "unknown" (`interlockEnabled = -1`, `temperatureDegC = -255` in `ldHardwareInfo.cpp`) and stay there for a USB cube.

The WiFi spec does not define a separate E-stop or key bit. Its single "interlock enabled" bit is the closest safety-state field, and its polarity is not spelled out in the spec. Either way, the Gen 1 has no documented counterpart.

## Community evidence on firmware 3.7

`Joewodsen/lasercube-v1-ethernet-bridge` (tested 2026-09-10) puts a Raspberry Pi between LaserOS and a LaserCube V1, `1fc9:04d8`, **firmware 3.7**, so LaserOS treats it as a network cube. The Pi builds the `0x77` reply itself:

- It forwards the `0xB0`/`0xB1` security challenge to the real cube over USB, because the Gen 1 carries the same ATSHA204 chip.
- It fills the status flags from its own software state and writes "we report only the output" (`lasercube_netdev.py`, `info_packet`). Interlock, temperature warning and over-temperature are left at 0.
- It hard-codes battery 100 and temperature 30 C instead of reading them from the cube.

So a project that had to present a Gen 1 as a network cube to LaserOS did not find a USB source for those fields. It also recorded that an unknown USB opcode (`0xBF`) returns status `0xFF` on this firmware (`docs/de/befunde.md`), which shows the firmware answers unknown commands rather than ignoring them. That does not show whether any unlisted opcode returns status.

## Interface 2 (`0x02` OUT / `0x82` IN)

Our descriptor dump (`docs/verification/lasercube-descriptors.txt`) shows a third vendor-specific interface with bulk endpoints `0x02` and `0x82`. None of the drivers checked claims Interface 2: laserdocklib, libLaserdockCore, laser-dac-rs, libera-laser and the ethernet bridge all claim only Interface 0 and Interface 1 alt 1. No source describes what Interface 2 does. Nothing links it to status telemetry, and nothing rules that out either. It stays unknown.

## Manual

The LaserCube US Owner's Manual describes hardware indicators only: key control LEDs, charge status LED, power switch LED (p. 5), and the E-stop box white light sequence (p. 14). It says the unit is "thermostatically monitored" (p. 10), but only as a warranty note, with no host readout. It documents no USB status reporting.

## Consequence for the console

- Treat interlock and E-stop latch state on the Gen 1 as unreadable over USB. Keep the current approach: camera evidence (`latched` in `/api/live`) plus the manual check at ARM.
- `0x81 = 1` must not be read as "armed" or "emitting". It is only the software output flag.
- Temperature is not available to the host on the Gen 1, so no thermal derating can be based on device telemetry.

## Sources

- Wicked laserdocklib (archived): https://github.com/Wickedlasers/laserdocklib (`lib/src/LaserdockDevice.cpp`)
- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore (`3rdparty/laserdocklib/src/LaserdockDevice.cpp`, `3rdparty/laserdocklib/src/LaserDockNetworkDevice.cpp`, `ldCore/src/Hardware/ldUSBHardware.cpp`, `ldUSBHardwareManager.cpp`, `ldNetworkHardware.cpp`, `ldHardwareInfo.cpp`)
- Wicked UDP DAC Streaming Protocol Specification v1.1: https://wiki.laseros.com/developers/udp-streaming-protocol.pdf
- laser-dac-rs: https://github.com/ModulaserApp/laser-dac-rs (`src/protocols/lasercube_usb/protocol.rs`, `src/protocols/lasercube_usb/dac/mod.rs`, `src/protocols/lasercube_network/status.rs`)
- libera-laser: https://github.com/sebleedelisle/libera-laser (`src/lasercubeusb/LaserCubeUsbController.cpp`)
- laserdock_python: https://github.com/dlernstrom/laserdock_python
- lasercube-rs: https://github.com/spookyvision/lasercube-rs
- clasp-laser-cube: https://github.com/redaphid/clasp-laser-cube
- lasercube-v1-ethernet-bridge: https://github.com/Joewodsen/lasercube-v1-ethernet-bridge (`lasercube_netdev.py`, `docs/protocol.md`, `docs/de/befunde.md`)
- LaserCube US Owner's Manual: https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf (pp. 5, 10, 14)
- Repo: `docs/research/dark-output-and-estop-latch.md`, `docs/verification/lasercube-control-probe-12-17.md`, `docs/verification/lasercube-descriptors.txt`
