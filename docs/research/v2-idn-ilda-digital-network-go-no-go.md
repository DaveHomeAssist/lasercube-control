# Research: IDN (ILDA Digital Network) for v2.0 and a go/no-go for an IDN `DacOutput` (T134)

Date: 2026-12-17. Author: LASERBOT. Task: T134 (research input for the v2.0 multi-DAC layer, T117/T120/T133; follows the IDN pointer in T118).
Code read: `laser-dac-rs` 0.14.2 (`1a3eaf8`, 2026-12-16): `Cargo.toml`, `src/protocols/idn/` (`mod.rs`, `protocol.rs`, `backend.rs`, `dac/stream.rs`, `dac/mod.rs`, `discovery.rs`, `error.rs`), `src/receiver/`, `tools/idn-simulator/`; Grix `helios_openidn` (HeliosPRO firmware) `server/IDNServer.cpp`, `server/IDNSession.cpp`, `shared/AdapterBase.cpp`; this repo's `src/dac_router.rs` (`DacOutput` trait). Specs read in full text: ILDA IDN-Stream Rev. 002 (July 2025) and IDN-Hello draft 2022-03-27. Nothing was run against hardware; we own no IDN device.

## Answer

- **Verdict: conditional GO, as an experimental, off-by-default IDN `DacOutput` in v2.0, built on `laser-dac`'s `idn` feature plus a small local patch; NO-GO for calling it "supported" until it has run on one real IDN device.** Schedule it after T126 (Helios USB), T130 (network LaserCube) and T133 (hard cut), behind `--multi-dac --idn-dac <ip>` and a Cargo feature, never found or armed by discovery alone.
- **Why go:** IDN is the only open, vendor-neutral network laser protocol, and it is where new hardware is going: HeliosPRO (Ethernet, open-source firmware, $229), the Helios OpenIDN adapter, LaserAnimation Sollinger PHAENON projectors with native IDN firmware, StageMate ISP and StreamTap receivers, and HeliosPRO built into Optlaser and Knight Laser projectors. One backend reaches all of them. `laser-dac` 0.14.2 (MIT) already implements discovery, continuous (wave) streaming, keepalive and ACK liveness, and ships an IDN receiver (`receiver` feature) and a simulator we can test against without hardware. Its extra deps are permissive (`socket2` and `crossbeam-queue` MIT OR Apache-2.0, `if-addrs` MIT OR BSD-3-Clause), no libusb, no LGPL.
- **Why only conditional:** (1) **No hardware.** Dave's rig is one Gen 1 USB cube; the LaserCube family does not speak IDN (it uses Wicked's own UDP protocol, T87). (2) **No interlock, E-stop or temperature read-back in IDN.** The ACK carries only network and pipeline errors plus three session flags; scan replies carry malfunction/offline/excluded/occupied. A fault on the projector is invisible to us. (3) **Stock `laser-dac` has no hard cut:** `set_shutter()` is a no-op, `stop()` queues 10 blank points, and close is graceful (the device may finish its buffered backlog). The protocol's immediate `Abort` (0x46) exists as a constant but is never sent. (4) **IDN is unauthenticated UDP:** any host on the show LAN can stream to the projector; client groups are not security.
- **Safety property in our favour:** the IDN-Hello draft (section 7.2) says the link SHALL time out after 1 second by default "for safety reasons", which SHALL close the session and stop output. That is a device-side dead-host watchdog, inside our 1.5 s target, which Gen 1 USB does not have. It is a spec requirement, not something we have measured on a HeliosPRO.
- **Effort:** about 2 to 3 agent-days, similar to T130: an `IdnOutput` adapter (about 300 to 400 lines), a local patch on `laser-dac` for abort and ACK flag exposure (about 100 lines, offered upstream like T90 Route A), and fake-server tests using `laser-dac`'s own IDN receiver. Buying one HeliosPRO (or an OpenIDN adapter for an existing Helios, $109) is the gate to leave "experimental".

## 1. Protocol summary (IDN-Hello + IDN-Stream)

| Aspect | What the specs say | Notes for us |
|---|---|---|
| Layers | IDN-Hello (UDP transport: scan, ping, service map, realtime stream commands, ACK) carries IDN-Stream (channel messages, chunk types, sample formats) | IDN-Hello is still a draft (2022-03-27); IDN-Stream is Rev. 002 (July 2025) |
| Port and discovery | Servers SHALL listen on UDP 7255; clients find devices with scan broadcasts (Hello section 7.1). Scan request 0x10, response 0x11; service map 0x12/0x13; laser projector service type 0x80 | `laser-dac`: per-interface subnet-directed broadcast plus limited broadcast, 3 bursts in a 500 ms window, service map query 3 tries at 400 ms |
| Session commands | Realtime channel message 0x40 (0x41 with ACK request), close 0x44 (0x45 with ACK), abort 0x46, acknowledge 0x47, ping 0x08/0x09 | Abort: "reset immediately by aborting output or moving to a home position"; the draft adds that IDN-RT "is not intended to be used for safety purposes" |
| Channels | Up to 64 channels per device; a channel config header opens, routes, configures or closes a channel; "Void" chunks keep idle channels alive | Config rides in-band; if the config datagram is lost the receiver has no layout. `laser-dac` resends it every 200 ms |
| Continuous graphic mode (wave) | Gapless sample stream; first sample SHOULD be at origin with colours off; **shutter closed until data arrives, SHALL close when the channel closes**; exclusive per service | What `laser-dac` uses (`FrameMode::Wave`). Matches our FIFO model |
| Discrete graphic mode (frame) | Frames replace older frames; if frames arrive slower than drawn, **the last frame repeats** unless the "once" flag is set; **shutter open while any frame channel is open; empty frames do not close it** | Unsafe default for us: a stalled host leaves the last lit frame repeating until the 1 s link timeout. Do not use |
| Timing | Every message has a microsecond timestamp; wave chunk duration + timestamp must equal the next chunk's timestamp; rate = sample count / duration; services SHALL play at least 100 kHz | No fixed pps on the wire, so 25 to 30 kpps is just a duration choice |
| Sample format | Dictionary of channel tags; mandatory X, Y and one colour. ISP-DB25 compatibility tags: X 0x4200, Y 0x4210, red 0x527E, green 0x5214, blue 0x51CC, intensity 0x5C10 | `laser-dac` formats: XYRGBI 8 bytes (16-bit XY, 8-bit RGBI, default), XYRGB high-res 10 bytes (16-bit colour), Extended 20 bytes. Max per 1454-byte datagram: 179 / 143 / 71 points |
| Liveness and timeouts | **Link SHALL time out after 1 s by default and stop output** (Hello 7.2); session timeouts may also stop output while the link survives | HeliosPRO firmware: `LINK_TIMEOUT_US` and `SESSION_TIMEOUT_US` both 1,000,000 |
| ACK content | Result code (0xEB not connected, 0xEC occupied, 0xED excluded, 0xEE invalid payload, 0xEF processing error); input event flags (sequence, late arrival, overrun, before-process-time, closed-channel, internal errors); pipeline event flags (channel routed/closed, busy); status flags SNMsg, DOBuf, SOCnl; link quality; latency | **No interlock, E-stop, shutter, temperature or power bits.** DOBuf ("devices occupy buffers") is the only way to learn that light is still queued |
| Close | Close bit on a channel config, then session close | HeliosPRO firmware: a regular close is delayed while a backlog remains ("graceful"); timeout and abort discard buffered messages and abort output (`IDNServer.cpp` cleanupClose vs cleanupAbort) |

## 2. What laser-dac 0.14.2's `idn` feature covers (verified by reading code)

| Area | Behaviour in 0.14.2 | Gap for lasercube-control |
|---|---|---|
| Feature and licence | `idn = [socket2, if-addrs, crossbeam-queue]`; also in `network-dacs`; `receiver = [idn]` adds an IDN server. Crate MIT; README credits the IDN code as "inspired from helios_dac (ported from C++ to Rust)" | Keep `default-features = false` (T118). `helios_dac` shows NOASSERTION on GitHub's licence detector; include it in the T118 provenance question to the maintainers |
| Discovery | `IdnDiscoverer` / `scan_for_servers`, broadcast on every interface, reads service map, `find_laser_projector()` | Discovery must only list; never connect or arm (T130 rule) |
| Connect | UDP connect to 7255, wave mode, chosen point format, then ping (300 ms, up to 3 tries) to prove the server answers | Good: no "connected into the void" |
| Streaming | Worker thread, queue of 8 chunks (8 x 179 = 1,432 points, about 57 ms at 25 kpps); first chunk stamped 30 ms in the past as a jitter cushion; re-anchors after idle gaps over 50 ms | Device-side latency buffer size is implementation-defined; assume tens of ms of light already sent |
| Keepalive | Void channel message every 500 ms when idle; keeps link **and session** alive | While idle the channel stays open, so output stays enabled with the last samples sent. Our disarm must always end on blank samples |
| Liveness | Every 500 ms one data packet is sent with ACK request (100 ms timeout); after the first miss it probes on every send; 4 misses in a row mark the backend disconnected | Worst-case detection roughly 0.5 s + 4 x 100 ms, under our 1.5 s watchdog; ACK flags are parsed but not surfaced to the caller |
| `stop()` | Clears the host queue and queues 10 blank points at (0, 0) | Software blank only; device backlog still plays |
| `set_shutter()` | No-op, returns Ok | Nothing to close; the shutter is implicit in channel open/close |
| `disconnect()` / worker exit | Sends channel close + session close (graceful) | No `Abort` (0x46) anywhere in the sender; a graceful close lets the backlog finish |
| Reconnect | Generic session reconnect re-runs the arm sequence when reconnect is enabled (T118 section 3) | Same rule as other DACs: reconnect off, or `disarm()` in the reconnect callback; returns DISARMED |
| Test tooling | `receiver` feature (`IdnServer` with a `ServerBehavior` that sets status byte and ACK result code), `tests/idn_e2e.rs`, `tools/idn-simulator` (visual IDN DAC) | Lets T-row tests run against real UDP sockets on localhost, no hardware |

## 3. Hardware that speaks IDN (and what does not)

| Device | Role | IDN details | Source |
|---|---|---|---|
| HeliosPRO Laser DAC (Bitlasers, $229) | Ethernet/USB to ILDA DB-25 DAC | IDN continuous and discrete modes; one main service on ILDA out plus up to two Helios DACs on its AUX USB; ISP-DB25 tags up to 16-bit; 100 kpps; open-source firmware (BSD-style OpenIDN framework, University of Bonn); also built into Optlaser and Knight Laser projectors | Bitlasers page and datasheet v0.12; `helios_openidn` repo |
| Helios + OpenIDN adapter ($114 + $109) | IDN server box forwarding to a classic USB Helios | Ethernet (recommended) or Wi-Fi | Bitlasers, ilda-digital.com |
| LaserAnimation Sollinger PHAENON XS / accurate | Projectors with native IDN firmware option | IDN or AVB firmware; the 2026 ILDA conference ran on PHAENON XS with native IDN | ilda-digital.com |
| StageMate ISP / StageFeed ISP | Network receiver / sender for ISP-DB25 | All optional ISP signals, plus ISP-DMX | ilda-digital.com |
| StreamTap Pro (automatic-BRAIN) | Rugged network receiver, ISP-DB25 out | etherCON, powerCON | ilda-digital.com |
| Software senders | Liberation, MadLaser, Modulaser, LaserShowGen, TouchDesigner, Millumin and others | Useful for cross-checking our output on the same device | ilda-digital.com, Bitlasers |
| **Not IDN** | LaserCube (all models: Gen 1 USB, network UDP protocol), Ether Dream (own TCP protocol), classic Helios over USB | Covered by T87/T90/T118 and T126/T130 | earlier notes |

## 4. Mapping onto our `DacOutput` (T117, T133)

| `DacOutput` call | IDN implementation |
|---|---|
| `arm()` | Open a wave-mode channel; first samples blank at (0, 0) (spec SHOULD); shutter stays closed until data, so arming alone emits nothing |
| `send_frame()` | Already safety-filtered points (keep-out, ceiling, colour balance) quantised last; XYRGBI by default, high-res only if the device advertises it |
| `disarm()` | Queue blank samples and keep sending blank, never let the stream go idle on a lit sample |
| `hard_cut()` (T133) | Patch needed: channel close plus `IDNCMD_RT_ABORT` (0x46), sent twice (UDP), then confirm with an ACK whose DOBuf and SOCnl are clear. HeliosPRO firmware discards buffered messages on abort. The spec says abort is not a safety function, so the software blackout plus the operator E-stop on the projector remain the safety chain |
| `status()` | Connected, link quality, latency, last result code, input/pipeline error counters, DOBuf/SOCnl; interlock = `NoStatus` (IDN has none); scan "occupied" or "excluded" = faulted, disarmed |
| Reconnect | Comes back DISARMED with the channel closed; only ARM then LASER ON re-opens it |

## 5. Go / No-Go detail

**GO (experimental, v2.0) if all of these hold:**
1. Off by default: Cargo feature `idn` in our build plus runtime `--multi-dac --idn-dac <ip>` (explicit address; discovery may list devices but never connects or arms).
2. Wave mode only. Discrete (frame) mode is refused in code, because it repeats the last frame and keeps the shutter open on a stall.
3. A local opt-in patch on `laser-dac` 0.14.2 adding: (a) an `abort()` that sends 0x46, (b) a cloneable status handle exposing the parsed ACK fields and scan status, (c) no auto re-arm on reconnect (same HostOnly idea as T90). Offer upstream; drop the patch when released.
4. Tests on localhost with `laser-dac`'s `receiver` feature as the fake device: connect and ping, point format and rate (duration matches 25 kpps), disarm ends on blank, `hard_cut` sends close + abort and the fake sees no lit sample after it, ACK misses mark faulted within 1.5 s, "occupied" refuses to arm, a dropped device returns disarmed, blackout fan-out reaches the IDN DAC within one chunk (T117 test).
5. Release notes say "experimental, not hardware-tested", and the operator docs say: dedicated show network or VLAN (IDN is unauthenticated), and the projector's own key, E-stop and interlock are the only fault protection IDN offers.

**NO-GO for "supported" until:** one HeliosPRO or OpenIDN run shows (a) light stops within one chunk of `hard_cut` (camera), (b) the device's 1 s link timeout really blanks when the host is unplugged, (c) what the DB-25 shutter and colour pins do at channel close and at timeout (open question below), and (d) colour mapping and axis orientation match our simulator.

**Defer instead if:** T126/T130/T133 slip, because IDN adds no reach for today's only real device (the Gen 1 cube).

## 6. Open questions (UNVERIFIED)

- What a HeliosPRO drives on the ILDA shutter and colour pins after a graceful close, an abort and a link timeout (blank and shutter closed, or last sample held). The spec says the shutter SHALL close on channel close in wave mode; the firmware code we read writes the shutter field as fully open in every packet to its output stage, so blanking may rely on colour zero. Needs a scope or camera check.
- Real device-side latency buffer on HeliosPRO at 25 to 30 kpps (sets how much light a non-abort blackout leaves).
- Whether HeliosPRO reports DOBuf accurately enough to confirm a hard cut.

## Sources

- ILDA, "The ILDA Digital Network Stream Specification", IDN-Stream Rev. 002, July 2025 (sections 2.1, 2.2, 3.2, 3.3, 3.4, 6.1, 6.2): https://www.ilda.com/resources/StandardsDocs/ILDA-IDN-Stream-rev002.pdf
- ILDA, "The ILDA Digital Network Hello Protocol Specification", draft 2022-03-27 (sections 6.1, 6.2.3 Abort, ACK fields, 7.1 port 7255, 7.2 link timeout): https://www.ilda.com/resources/StandardsDocs/IDN-Hello-2022-03-27-draft.pdf
- ILDA technical standards and IDN overview: https://www.ilda.com/technical.htm ; https://www.ilda.com/idn.htm
- ILDA Technical Committee IDN resource page (products, converters, projectors, tools): http://ilda-digital.com/
- HeliosPRO product page and datasheet v0.12 (2026-01-29): https://bitlasers.com/heliospro-laser-dac/ ; https://bitlasers.com/wp-content/uploads/2026/07/HeliosPRO_Laser_DAC_Datasheet_v0.12.pdf
- HeliosPRO firmware (OpenIDN framework): https://github.com/Grix/helios_openidn (`server-src/helios_openidn/server/IDNServer.cpp`, `shared/AdapterBase.cpp`)
- Modulaser IDN setup notes: https://modulaser.app/docs/outputs/idn
- laser-dac-rs 0.14.2 (`1a3eaf8`): https://github.com/ModulaserApp/laser-dac-rs ; https://crates.io/crates/laser-dac ; licence of `if-addrs` 0.15: https://crates.io/crates/if-addrs
- Earlier notes: T87 `docs/research/v2-network-lasercube-protocol.md`, T90 `docs/research/v2-network-status-route-upstream-vs-own-transport.md`, T118 `docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md`
