# lasercube-control v1 Architecture

## Stack (Mickey / macOS 27 & Cross-Platform)
- **Core Engine:** Rust (`laser-dac 0.14.2` MIT, `rusb` with vendored `libusb 1.0.27`, zero async runtime).
- **Operator UI:** Viewport-locked (`100dvh`, zero page scroll) local web console served at `http://127.0.0.1:8765`.
- **External Control:** UDP OSC 1.0 receiver (`127.0.0.1:9000` default) for Stream Deck XL (Companion), Millumin, and QLab.
- **Hardware Safety:** Firmware 3.7 (`LC207200086` / USB `431FD0D000000335`) boots with `output_enabled = 1`; software explicitly sends `SET_OUTPUT(0)` on connect and disarm, enforces `SafetyFilter` via `FrameSessionConfig::with_output_filter`, and never auto-rearms on reconnect or mode switch.

## Module Map (`src/`)
| Module | Responsibility |
|---|---|
| `safety.rs` | `OutputState` (`Disarmed` -> `Armed` -> `LaserOn`), master dimmer, X/Y flip, scale/rotation/offset, keep-in zone + keep-out masks, Show Mode dwell guard, 25 kpps cap |
| `patterns.rs` | Built-in 25 kpps geometric/beam generators (fans, tunnels, sheets, polygons, single-stroke vector text, test grid, RGB bars) |
| `ilda.rs` | Pure-Rust ILDA `.ild` parser (Formats 0, 1, 4, 5; multi-frame animations; BGR -> RGB conversion) |
| `svg_path.rs` | Pure-Rust SVG vector importer (single `.svg` & `frame1.svg..` sequences) + constant-velocity path resampler + bounding-box framing preview |
| `burn.rs` | Separately gated Burn / Engraving controller (low-power Framing Preview, Blue 445 nm vs Full RGB 1.2 W selector, multi-pass + cooldown, hard job watchdog timer) |
| `cues.rs` | Show Mode Cue Pad Grid (12 pads addressable by UI or `/lasercube/cue/<n>`) |
| `osc.rs` | Pure-Rust UDP OSC 1.0 receiver (`/lasercube/cue/<n>`, `/lasercube/blackout`, `/lasercube/dimmer`, `/lasercube/mode`) |
| `usb_output.rs` | `laser-dac-rs` `FrameSession` wrapper (`--allow-usb` gated, `SafetyFilter`, 2 ms startup blank, `IdlePolicy::Blank`, auto-disarm on disconnect) |
| `probe.rs` | Strictly read-only Interface 0 (`0x01`/`0x81`) control register probe |
| `server.rs` + `ui/index.html` | Local HTTP API, 60 Hz frame feeder, 1500 ms UI heartbeat watchdog, and viewport-locked operator console |

## Beyond v1 (status 2026-12-18)
- Audio input (`audio.rs`), DMX (`dmx.rs`), MIDI (`midi.rs`), timecode (`timecode.rs`) and the `DacOutput` multi-DAC layer (`dac_router.rs`) are on main behind flags; the v1.5 simulator gate passed at `2f117a3`. See `TASKS.md` for the full module list and status.
- Still queued: raster / hatch-fill engraving (T148) and extra network/USB DACs (IDN, WiFiCube, Helios, Ether Dream).
