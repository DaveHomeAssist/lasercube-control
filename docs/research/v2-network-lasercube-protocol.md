# Research: v2.0 prep, LaserCube WiFi/Ethernet protocol vs Gen 1 USB, and what laser-dac 0.14 supports (T87)

Date: 2026-12-17. Author: LASERBOT. Task: T87 (v2.0 multi-unit / network DAC prep, ROADMAP section 5).
Code read: `laser-dac-rs` 0.14.2 (`1a3eaf8`, `src/protocols/lasercube_network/`), Wicked `libLaserdockCore` `c77cdc2` (`3rdparty/laserdocklib/src/LaserDockNetworkDevice.cpp`, `ldCore/src/Hardware/ldNetworkHardware.cpp`). Vendor pages: LaserOS model comparison, LaserCube User Wiki (Ultra MK2 & Pro manual v1.6 for firmware 2.2, WiFi quick start), X-Laser WiFi manual and FAQ. Nothing was sent to any cube.

## Answer

- **Who speaks the network protocol:** every LaserCube except the Gen 1 USB cubes. Current: **LaserCube WiFi 1.2W and 2.5W**, **Ultra MK2 6W and 10W**, **Pro 3W and 6W**. Discontinued but same protocol family: Ultra MK2 2.5W and 7.5W, first-generation Ultra, the 2021 2.5W Pro. Gen 1 "USB LaserCube" (1W, 2W, Nick's 1.2W `LC207200086`, Micro USB, no RJ45) is the only USB-DAC family. The USB-A port on Ultra MK2 / Pro is for a MIDI controller, not a host link.
- **Big differences from Gen 1 USB:** UDP on ports 45456/45457/45458 instead of libusb bulk transfers (no Zadig/libusbK driver); broadcast discovery; 10-byte samples with **12-bit colour** (USB: 8 bytes, 8-bit colour); a ~6000-sample device buffer with free-space ACKs (USB ring buffer is 768 on our unit); and a `GET_FULL_INFO` (`0x77`) status packet that **does** report output, interlock, temperature warning, over-temperature, packet errors, battery and temperature in °C. Gen 1 USB reports none of those (T33).
- **laser-dac 0.14.2 already has a full LaserCube network driver** (feature `lasercube-network`): discovery, `0x77` parsing, per-connection-mode pacing profiles, ACK-driven flow control, stale-comms detection, serial-based stable IDs. Our `Cargo.toml` only enables `lasercube-usb`, so v2.0 starts by adding the feature.
- **Main gaps for us:** (1) the parsed status (interlock, temperature) is **not reachable through the public API**: `LaserCubeNetworkBackend::diagnostics()` is public, but the backend's constructor is `pub(crate)` and you only get it type-erased inside `BackendKind`; (2) the worker **re-sends `SET_OUTPUT(1)` on its own** when a status poll shows output off while it intends on, including while the interlock bit says the cube is not armed, so light can come back after an interlock or E-stop cycle without operator action, which breaks our "never auto re-enable" rule (T43); (3) no `blank_frame()` or interlock/over-temperature hook exists, so blackout-on-fault has to be ours.

## Model map

| Model | Status | Host link for DAC streaming | Protocol | Notes |
|---|---|---|---|---|
| LaserCube 1W / 2W / 1.2W (Gen 1, "USB LaserCube") | discontinued | Micro USB | Gen 1 USB (VID `0x1fc9` PID `0x04d8`), what v1.0 drives | no RJ45, no status read-back (T33) |
| LaserCube WiFi 1.2W, 2.5W | current | WiFi (2.4 GHz) or RJ45 Ethernet | network UDP | 4 modes: WiFi Server (cube AP, 192.168.1.1), WiFi Client (WPS), LAN Server, LAN Client |
| LaserCube Ultra MK2 6W, 10W | current | WiFi (RP-SMA antenna) or RJ45 100 Mbps | network UDP | also ILDA in/out, DMX, Art-Net, standalone CubeOS (firmware 2.2); RJ45 interlock ports |
| LaserCube Pro 3W, 6W | current | as Ultra MK2 | network UDP | compact Ultra MK2, ILDA in only |
| Ultra MK2 2.5W, 7.5W; Ultra (gen 1); 2.5W Pro (2021) | discontinued | WiFi / Ethernet | network UDP | covered by Wicked's EU declaration (2026-10-13) |

laser-dac-rs and Wicked both treat all network cubes with one driver; model is reported in `0x77` (byte 37 model number, bytes 38-63 model name). The laser-dac-rs README says "Ethernet is recommended for production output".

## Protocol differences

| Aspect | Gen 1 USB (v1.0) | Network LaserCube (v2.0) | Source |
|---|---|---|---|
| Transport | USB bulk + control via libusb; Windows needs WinUSB/libusbK (Zadig) | UDP/IPv4. Alive port **45456**, command port **45457**, data port **45458**. Commands sent twice (`command_repeat_count = 2`) because UDP can drop | `LaserDockNetworkDevice.cpp` constants; `protocol.rs` |
| Discovery | enumerate VID/PID, read serial | broadcast `0x27` (alive) to 45456 and `0x77` to 45457 on every interface; cube answers `[0x27,0x00]` and a 64-byte full-info; dedup by IP, stable ID from serial (bytes 26-31) | `discovery.rs` |
| Commands | `0x80`-`0x8E` on USB control (T33 table) | `0x77` GET_FULL_INFO, `0x78` enable buffer-size reply on data, `0x80` SET_OUTPUT, `0x82` SET_RATE, `0x8A` free samples, `0x8D` clear ring buffer, `0xA0` DAC buffer threshold (firmware > 1.23 or model >= 10), `0x97` set NV model info (Wicked only). `0xB0/0xB1` security challenge exists but Wicked's network code has it commented out, and laser-dac-rs never sends it | `command.rs`; `LaserDockNetworkDevice.cpp` |
| Sample format | 8 bytes: `rg` (R low byte, G high), `b`, `x`, `y`; colour 8-bit, XY 12-bit | 10 bytes: `x, y, r, g, b` each u16 LE, all **12-bit** (0..4095); Y inverted by laser-dac; intensity folded into RGB | `lasercube_usb/protocol.rs`; `lasercube_network/protocol.rs` |
| Data packet | USB bulk transfer | header `[0xA9, 0x00, packet_seq, transfer_seq]` + up to **140** samples (WiFi Server) or **80** (Ethernet / client modes, unknown); `0x9A` compressed variant defined by Wicked, unused by laser-dac | `packetizer.rs`, `profiles.rs` |
| Buffer and flow control | ring buffer 768 samples on our unit, host polls `0x8A` | device buffer default 6000 (real value from `0x77` bytes 21-22); cube ACKs free space on each data packet (`0x8A`, seq); host keeps the device at most **2000** (WiFi Server, 4 ms wait) or **1800** (others, 6 ms) samples deep; ESP32 limit of 20 UDP packets per burst | `ack.rs`, `pacing.rs`, `profiles.rs`; Wicked `max_udp_packets = 20` |
| Point rate | `0x84` max; we run 25-30 kpps | default 30000; max from `0x77` bytes 14-17; laser-dac clamps to it | `mod.rs` |
| Status / telemetry | `0x81` output flag only; no interlock, latch or temperature (T33) | `0x77` every 250 ms idle, 2500 ms active: byte 5 bit 0 output, bit 1 interlock, bit 2 temperature warning, bit 3 over-temperature, bits 4-7 packet errors (firmware 0.13+; older: bits 3/4/5); byte 23 battery % (255 = on mains); byte 24 temperature °C (signed); byte 25 connection type (0 LAN server, 1 WiFi server, 2 LAN client, 3 WiFi client) | `status.rs`; `LaserDockNetworkDevice.cpp` lines 340-440 |
| Link loss | USB error / `NoDevice` at once | no packets: Wicked flags disconnected after 4000 ms, laser-dac after **6000 ms** (`COMMS_STALE_TIMEOUT`); connect fails fast after a 300 ms x 3 handshake | `transport.rs`, `handle.rs` |
| Multi-cube | one USB device per cube, hub OK | many cubes on one LAN via the two client modes (X-Laser FAQ); each cube is its own IP; laser-dac scan returns up to 10 per scan | X-Laser FAQ; `discovery.rs` |
| Arming | keys ON, E-stop OUT, GREEN (STATUS.md) | same idea; key must be cycled after power-on or after the interlock opens and closes; LaserOS shows "Interlock is not enabled on cube" until armed | LaserCube WiFi quick start; Ultra MK2 quick start |

**Interlock bit polarity:** Wicked's code names the flag `interlock_enabled`, and LaserOS's "Interlock is not enabled on cube" means "not armed", so 1 most likely means armed / interlock satisfied. laser-dac-rs's warning text reads the same bit as "interlock OPEN". Treat polarity as **unverified** until a network cube is tested with the E-stop in and out.

## What laser-dac 0.14.2 supports

| Feature | 0.14.2 | Note for us |
|---|---|---|
| Discovery (all interfaces, passive listener, serial IDs, legacy IP alias) | yes | via the `Discoverer` trait / `DacDiscovery` |
| Connect with safe startup: `SET_OUTPUT(0)`, buffer-size reply on, rate, threshold | yes | no `0x8D` clear at startup (a test asserts it) |
| Streaming with ACK pacing, connection profiles, oversleep catch-up | yes | Stream/Frame APIs, `OutputModel::NetworkFifo` |
| Status parse incl. interlock, temps, battery, packet errors | yes, internally | **not exposed** through `BackendKind` or Stream; only log lines |
| Diagnostics struct (RTT, ACK age, queue, errors, status) | yes | `LaserCubeNetworkBackend::diagnostics()`, unreachable from outside the crate |
| Output reconcile from status | yes | re-sends `SET_OUTPUT(1)` if the cube reports off while intent is on (even with the interlock bit set); conflicts with our no-auto-re-enable rule |
| Stale-link detection, reconnect | yes (6 s stale; Stream `ReconnectConfig`) | Stream reopens the shutter while still armed (same pattern T43 flagged for USB) |
| `blank_frame()` helper | **no** (not in 0.14.2) | send our own blank points + `stop()` / `set_shutter(false)` |
| Interlock / over-temperature callbacks, auto-blackout | **no** | must poll status ourselves |
| Security `0xB0` challenge, compressed `0x9A`, `0x97` | no | not needed to stream |

## v2.0 gap list

1. **Enable `lasercube-network`** in `Cargo.toml` (pulls `socket2`, `if-addrs`, `crossbeam-queue`); no driver install on any OS. Check macOS local-network permission and Windows firewall prompts for UDP 45456-45458.
2. **Status access:** upstream PR to laser-dac-rs exposing `LaserCubeNetworkStatus` (e.g. a status accessor on `BackendKind` or a status callback), or drive the transport ourselves the way `usb_output.rs` drives `DacController`. Without it, interlock and temperature never reach the UI.
3. **Safety rule on network cubes:** disable or override the output reconcile so we never send `SET_OUTPUT(1)` except on ARM then LASER ON; on interlock-not-armed, over-temperature or stale comms, go DISARMED and require operator re-arm. Mirror the T43 reconnect assertions for UDP (packet loss, cube power cycle, WiFi drop, DHCP change).
4. **Colour depth:** our safety chain and colour presets end at 8-bit for USB; network takes 12-bit, so keep `LaserPoint` u16 to the backend and re-check T20/T2 min floors per model.
5. **Pacing:** 6 s stale timeout is too slow for our watchdog (T63 targets 1.5 s). Use ACK age from our own path, not `is_connected()`.
6. **Multi-unit:** one blackout plane must send `SET_OUTPUT(0)` to every cube (repeat, UDP is lossy) and verify via the next `0x77` (output bit 0) within 250 ms; one dropped cube must not stall others (ROADMAP exit gate). Identify cubes by serial, not IP.
7. **Interlock polarity test** on a real network cube before any UI wording.
8. **Hardware:** we have no network cube. A WiFi 1.2W/2.5W is the cheapest test unit; the Ultra MK2/Pro add ILDA/DMX but use the same protocol.

## Sources

- laser-dac-rs 0.14.2: https://github.com/ModulaserApp/laser-dac-rs (`1a3eaf8`): `src/protocols/lasercube_network/{protocol,command,status,profiles,packetizer,ack,pacing,discovery,backend,transport}.rs`, `transport/{handle,worker,state}.rs`, `src/backend.rs` (`BackendKind`), `src/presentation/output_model/mod.rs`, `Cargo.toml` features, README
- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore (`c77cdc2`): `3rdparty/laserdocklib/src/LaserDockNetworkDevice.cpp`, `ldCore/src/Hardware/ldNetworkHardware.cpp`
- LaserOS, Compare LaserCube models: https://www.laseros.com/us/lasercube-models/
- LaserCube User Wiki, Ultra MK2 & Pro Manual (v1.6, firmware 2.2): https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/
- LaserCube User Wiki, Quick start Ultra MK2: https://wiki.laseros.com/start/ultra-mk2/ ; Quick start WiFi: https://wiki.laseros.com/start/wifi/
- X-Laser, LaserCube WiFi manual (covers USB and network cubes): https://files.x-laser.com/Product_Manuals/Lasercube_Wifi_Manual.pdf
- X-Laser, LaserCube FAQ (multi-cube): https://www.xlaser.com/pages/lasercube-faq
- Repo: `Cargo.toml`, `src/usb_output.rs`, `docs/research/gen1-fw37-usb-status.md` (T33), `docs/research/gen1-usb-disconnect-recovery.md` (T43), `ROADMAP.md` section 5
