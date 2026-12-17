# LaserCube 1.2W: Read-Only Control Endpoint Probe (2026-12-17)

- **Device:** `USB\VID_1FC9&PID_04D8\431FD0D000000335` (casing label `LC207200086`)
- **Host:** Windows PC (`DESKTOP-OAURU90`), `libusbK`, **Interface 0 only**
- **Safety state:** Both physical keys OFF, E-stop engaged
- **Pipes:** `0x01` Bulk OUT (64B), `0x81` Bulk IN (64B)

## Measured Control Registers

| Cmd | Field | Value | Raw (first 8 bytes) |
|---|---|---|---|
| `0x81` | `output_enabled` | `1` | `81 00 01 00 00 00 00 00` |
| `0x83` | `current_dac_rate` | `1000` | `83 00 E8 03 00 00 00 00` |
| `0x84` | `max_dac_rate` | `64000` | `84 00 00 FA 00 00 00 00` |
| `0x85` | `sample_element_count` | `4` | `85 00 04 00 00 00 00 00` |
| `0x86` | `iso_packet_sample_count` | `64` | `86 00 40 00 00 00 00 00` |
| `0x87` | `min_dac_value` | `0` | `87 00 00 00 00 00 00 00` |
| `0x88` | `max_dac_value` | `4095` | `88 00 FF 0F 00 00 00 00` |
| `0x89` | `ringbuffer_capacity` | `768` | `89 00 00 03 00 00 00 00` |
| `0x8A` | `ringbuffer_free_space` | `768` | `8A 00 00 03 00 00 00 00` |
| `0x8B` | `firmware_major` | `3` | `8B 00 03 00 00 00 00 00` |
| `0x8C` | `firmware_minor` | `7` | `8C 00 07 00 00 00 00 00` |
| `0x8E` | `bulk_packet_sample_count` | `64` | `8E 00 40 00 00 00 00 00` |

## Engineering & Safety Implications
1. **Firmware 3.7** confirmed. Hardware `max_dac_rate` is `64,000 pps`; our `25,000 pps` software ceiling for Gen 1 AT-25K scanners stays well inside hardware capability.
2. **Ring buffer is 768 samples** (~30.7 ms at 25 kpps), with 64-sample (512-byte) bulk transfers.
3. **CRITICAL — `output_enabled = 1` at rest:** Firmware boots with `output_enabled = 1`; only the physical keys and E-stop hold emission off. Software MUST send `SET_OUTPUT(0)` (`0x80 0x00`) on connect and on disarm (and read `0x81` back to confirm `0`).
4. **Read-only probe discipline:** `laser_dac::protocols::lasercube_usb::Stream::open()` is **not** read-only (it claims Interface 1 Alt 1 and sends `0xC0` runner-mode toggle packets). `lasercube-control probe-info` therefore uses `rusb` directly on Interface 0 only with strictly read-only `GET` opcodes.
