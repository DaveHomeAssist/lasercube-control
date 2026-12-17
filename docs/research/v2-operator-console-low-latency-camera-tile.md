# Research: Low-latency camera tile in the operator console over Tailscale (T176)

Date: 2026-12-17. Author: LASERBOT. Task: T176 (v2.0 remote monitoring).
Hardware/network in scope: 720p (1280x720) 15 fps USB webcam on Nick's Windows laptop (currently served locally as HTTP MJPEG at `http://127.0.0.1:8770/stream`), viewed in the operator console (`src/ui/index.html`) over Tailscale (direct WireGuard UDP or DERP relay).
Code read: `Cargo.toml` (sync `std::net`, no async runtime), `src/server.rs` (`TcpListener`, `Connection: close`), `src/cam.rs` (pure-Rust MJPEG SOI/EOI reader, `320x180` @ 0.5 Hz telemetry decode), `src/ui/index.html` (`camTile`, `<canvas id="scope">`, `ksEdit`), `tools/camrec/camrec.py`, and 720p JPEG fixture sizes in `tools/camwatch/fixtures/*720p*.jpg`. External sources checked on 2026-12-17: crates.io API (`webrtc`, `str0m`, `tungstenite`, `openh264`), Transitive Robotics WebRTC latency breakdown (May 2026), Tailscale connection-types docs (Jun 2026), Chromium Issue 581933405. Nothing was run on hardware for this note.

## Answer

**Recommended transport for v2.0: WebSocket binary JPEG with single-in-flight ACK (latest-frame passthrough)** using `tungstenite` (`0.30.0`, MIT OR Apache-2.0) on a dedicated thread, paired with a **client-side SVG/Canvas overlay** for beam alignment and safety zones.

- **Why WS binary JPEG wins over WebRTC and raw MJPEG here:**
  1. **Zero video re-encoding on the Windows laptop:** Nick's webcam server already outputs 1280x720 JPEG frames (`tools/camwatch/fixtures/*720p*.jpg` measure **22.9 to 27.3 KB** for typical dark/lit laser scenes, up to **92.5 KB** on bright complex scenes). `src/cam.rs` already splits those SOI/EOI JPEG frames. Forwarding the latest raw `Arc<Vec<u8>>` over WebSocket costs **< 1% CPU (est.)** and keeps the 25 kpps USB laser thread completely undisturbed.
  2. **Fits our sync `std::net` server:** `Cargo.toml` has no Tokio/async runtime. `tungstenite` works directly on `std::net::TcpStream`, whereas `webrtc-rs` pulls in Tokio and neither `webrtc-rs` nor `str0m` includes an H.264/VP8 encoder.
  3. **Fixes MJPEG's fatal browser flaws:** Single-in-flight ACK (client sends a 1-byte ack after `createImageBitmap` + `drawImage`, server skips any older frames) eliminates TCP head-of-line lag buildup on Tailscale DERP relays, avoids Chromium's long-running `<img>` MJPEG memory leak, pauses cleanly when the tab is hidden, and carries exact frame-age telemetry.
  4. **Zero Tailscale/HTTPS friction:** Tailscale already encrypts traffic end-to-end with WireGuard. WS JPEG works over plain `ws://` on a Tailscale IP without ICE/STUN/TURN or HTTPS certificate setup.
- **Latency (est. glass-to-glass on Tailscale direct):** **~120 to 160 ms** (~100 ms USB webcam capture floor + 1 to 30 ms Tailscale RTT + ~10 ms JPEG transfer + 5 to 15 ms browser decode/paint). Bandwidth is **~2.0 to 3.3 Mbps** at 10 to 15 fps (typical 26 KB frame).
- **When to escalate to WebRTC later:** Only if Dave needs remote monitoring over constrained cellular/WAN links (< 1 to 1.5 Mbps). In that case, run a **sidecar media server (`go2rtc` or `MediaMTX`)** on the Windows laptop rather than embedding a Rust WebRTC stack + H.264 encoder into `lasercube-control`.
- **Effort:** **~1.0 to 1.5 agent-days** for WS binary JPEG + client-side SVG/Canvas overlay tile (vs ~4 to 7 agent-days for embedded Rust WebRTC).

## 1. Current codebase and webcam baseline

Measured facts from this repository:
- **Server (`src/server.rs`, `Cargo.toml`):** Synchronous `std::net::TcpListener` serving `Connection: close` HTTP/1.1 responses. No async runtime (`tokio`, `smol`, `hyper`, `axum` are not in `Cargo.toml`).
- **Camera watcher (`src/cam.rs`):** Already connects to Nick's local MJPEG stream (`http://127.0.0.1:8770/stream`) on a dedicated background thread, splits JPEG frames on SOI/EOI markers, and decodes at most 1 frame every 2 s (`MIN_DECODE_INTERVAL`) at `320x180` into an isolated `SharedCam` mutex (never shared with `usb_output.rs`).
- **Actual 720p JPEG frame sizes (`tools/camwatch/fixtures/*720p*.jpg`):**
  - Dark/lit laser scenes (10 fixtures): **22,881 to 27,311 bytes** (~25.5 KB median).
  - Bright detailed LED/room fixture (`dark_720p_leds_143417.jpg`): **92,452 bytes** (~90.3 KB).
  - Implied raw MJPEG/WS-JPEG bitrate at 25.5 KB/frame: **~2.0 Mbps at 10 fps**, **~3.1 Mbps at 15 fps** (spiking to ~7 to 11 Mbps on bright complex scenes).
- **Tailscale precedent (`tools/camrec/camrec.py`):** Already pulls `http://100.123.118.113:8770/stream` over Tailscale from Nick's PC to Mickey for H.264 recording.

## 2. Transport comparison over Tailscale

| Criterion | WebSocket binary JPEG (latest-frame ACK) [Recommended] | HTTP MJPEG (`multipart/x-mixed-replace`) | WebRTC (H.264 / VP8 over RTP/UDP) |
|---|---|---|---|
| **Glass-to-glass latency (Tailscale direct)** | **~120 to 160 ms (est.)** (100 ms cam floor + RTT + ~20 ms xfer/decode) | **~120 to 250 ms initially (est.)**, drifts to **1 to 5+ s** after brief stalls | **~130 to 180 ms** (100 ms cam floor + 10 ms enc + 10 ms WebRTC + 10 ms dec + RTT; Transitive Robotics 2026) |
| **Tailscale DERP relay behavior** | Degrades gracefully: drops stale frames, keeps latency bounded (~180 to 300 ms est., lower fps) | Poor: TCP buffers queue old frames, creating multi-second lag until user reloads | Complex: ICE must fall back to TCP/DERP or TURN; double-encapsulation over Tailscale WireGuard |
| **Bandwidth (720p @ 10-15 fps)** | **~2.0 to 3.3 Mbps** typical (peaks ~11 Mbps on bright scenes) | **~2.0 to 3.3 Mbps** typical (cannot adapt fps per client) | **~0.5 to 1.5 Mbps** (temporal compression; best for slow WAN/cellular) |
| **Windows laptop CPU (Nick's PC)** | **< 1% CPU (est.)** (zero re-encode; raw JPEG passthrough from `:8770`) | **< 1% CPU (est.)** (zero re-encode) | **~10% to 25% of 1 core (est.)** for software H.264/VP8 transcode from MJPEG (lower with HW Media Foundation/NVENC/QuickSync) |
| **Browser stability (multi-hour show)** | High: `createImageBitmap` + `bitmap.close()` on `<canvas>` keeps heap flat; pauses on hidden tab | Known risk: Chromium `<img>` MJPEG streams leak memory on long runs (Chromium Issue 581933405) and hold an HTTP/1.1 connection slot | High: native `<video>` hardware decode |
| **HTTPS / Secure Context over Tailscale** | Works over plain `http://` + `ws://` on Tailscale IP (already WireGuard-encrypted) | Works over plain `http://` | Practical friction: requires SDP signaling, ICE over CGNAT `100.64.0.0/10`, and HTTPS (`tailscale serve`) for clean browser policy compliance |
| **Frame timestamp / age metadata** | Native: prepend 8-byte UTC ms header to each binary WS frame for live lag badge | None (browser `<img>` hides per-frame timing) | Available via `getStats()` / RTP timestamps (more client code) |
| **New Rust deps & effort** | `tungstenite` only; **~1.0 to 1.5 agent-days** | Zero new crates; **~0.5 agent-day** | Heavy (`str0m`/`webrtc` + encoder); **~4 to 7 agent-days** (or ~1 to 2 days via sidecar) |

### Key latency insight from published measurements
Transitive Robotics' May 2026 glass-to-glass breakdown (using an infinite-mirror timecode setup) established that **~100 ms of latency is fixed in the USB camera sensor and USB bus**, while H.264 encode (~10 ms), WebRTC transport (~10 ms), and decode (~10 ms) are small by comparison. Because the camera/USB floor is ~100 ms regardless of transport, **WebRTC cannot beat WS binary JPEG by more than ~10 to 30 ms on a healthy Tailscale direct link**, while adding an entire H.264 encode stage and complex NAT/ICE plumbing.

### Tailscale network notes
Per Tailscale's connection-types documentation (validated June 2026):
- **Direct connections** use peer-to-peer WireGuard UDP (lowest latency, highest throughput).
- **DERP relayed connections** fall back to HTTPS/TCP via a regional Tailscale relay when NAT traversal fails.
- Because Tailscale already encrypts all traffic at the WireGuard layer, running WebRTC DTLS+SRTP inside WireGuard encrypts video twice without a security gain, while TCP-based WS JPEG with **single-in-flight ACK** prevents TCP send-buffer bloat even on a DERP link.

## 3. Rust WebRTC crates vs browser-side / sidecar options

Verified against crates.io on 2026-12-17:

| Option | Crate / Tool | Version & License | Async runtime required? | Includes video encoder? | Fit for `lasercube-control` |
|---|---|---|---|---|---|
| **WS binary JPEG [Recommended]** | `tungstenite` | `0.30.0` (MIT OR Apache-2.0, MSRV 1.85) | **No** (sync `std::net::TcpStream`) | Not needed (passthrough JPEG) | **Best fit:** tiny dep delta, sync, zero transcoding CPU, zero impact on 25 kpps USB thread |
| **Rust WebRTC (Sans-IO)** | `str0m` | `0.26.0` (MIT OR Apache-2.0, MSRV 1.89) | **No** (Sans-IO; 18 direct normal deps) | **No** (still needs `openh264` 0.9.10 BSD-2-Clause or `ffmpeg`) | Best Rust WebRTC crate if embedded WebRTC is ever required, but still forces MJPEG decode + H.264 encode on the laser host |
| **Rust WebRTC (async)** | `webrtc` (`webrtc-rs`) | `0.21.4` (MIT/Apache-2.0) | **Yes** (`tokio` + `futures`, 12 direct normal deps, large tree) | **No** (still needs `openh264` or `ffmpeg`) | Poor fit: introduces Tokio into a deliberately sync safety-critical binary |
| **Sidecar WebRTC server** | `go2rtc` or `MediaMTX` | Standalone Go binary (MIT) | Separate OS process | Uses `ffmpeg` / HW accel if transcoding | **Best WebRTC fallback** if cellular/WAN (< 1 Mbps) is needed later: keeps `lasercube-control` lean and lets the browser connect directly to the sidecar's WHEP/WebRTC endpoint |
| **Browser-side WebRTC** | Browser `RTCPeerConnection` | Native Web API | Client-only | Client only decodes | Always used as the viewer for any WebRTC server, but cannot capture the remote laptop's USB webcam without a server-side sender |

## 4. Beam-alignment overlays: client-side SVG/Canvas vs server-side burn-in

**Recommended: Client-side SVG (or 2D Canvas) layered directly over the video `<canvas>`** (`position: relative` container with stacked `<canvas id="camVideo">` and `<svg id="camOverlay" viewBox="0 0 1280 720">`).

| Approach | Server CPU | Visual sharpness | Interactivity | Recommendation |
|---|---|---|---|---|
| **Client-side SVG over `<canvas>`** | **Zero** | Crisp vector lines/handles at any zoom | Native drag handles (matches existing `ksEdit` in `src/ui/index.html`), instant layer toggles | **Use this** |
| **Server-side burned-in pixels** | High (must decode every 720p JPEG, draw, and re-encode JPEG) | Blurry JPEG artifacts around thin lines/text | None (requires round-trip per mouse move) | **Reject** |

### Overlay layers to support
1. **Laser-to-camera homography projection (post-calibration):** Project the active **keep-in box**, **keep-out masks**, **attenuation zones**, and **4 calibration corner pins** from laser/DAC space `[-1, 1]^2` into camera pixel coordinates `(u, v)` using the 3x3 homography `H_cam` fitted during calibration (see T177).
2. **Uncalibrated guard:** When no valid camera-to-laser homography is stored (or when `src/cam.rs` reports `CAMERA MOVED`), **hide** laser-space safety overlays and show an amber `UNCALIBRATED / CAMERA MOVED` badge so an operator never trusts misaligned mask boxes.
3. **Live telemetry HUD (corner badge):** `LIGHT` / `DARK` / `NO SIGNAL` verdict from `/api/live`, measured frame age in ms, and current fps. Never use red for normal camera status (red is reserved for live beam and BLACKOUT in `src/ui/index.html`).

## 5. Concrete architecture and safety rules for implementation

1. **Shared latest-frame slot in `src/cam.rs`:** When the existing MJPEG reader extracts a complete JPEG (SOI..EOI), publish `Arc<LatestFrame { seq: u64, captured_ms: u64, jpeg: Vec<u8> }>` into a dedicated `Arc<Mutex<Option<Arc<LatestFrame>>>>` + `Condvar`, separate from both `SharedCam` and `usb_output.rs`.
2. **WebSocket endpoint `/ws/cam` in `src/server.rs`:**
   - Accept upgrade via `tungstenite::accept` on a worker thread (hard cap: **max 4 concurrent camera clients** so remote viewers cannot starve sockets or memory).
   - Optional query param `?max_fps=10` (default 10 fps, cap 15 fps).
   - **Single-in-flight pacing:** Send one binary message `[u64 captured_ms BE][raw JPEG bytes]`, then wait for a 1-byte client ACK before waiting on the `Condvar` for `seq > last_sent_seq`. Any intermediate frames are skipped automatically.
   - Bind note: today `src/server.rs` binds `127.0.0.1:{port}`; remote Tailscale viewing requires either an explicit opt-in `--bind <tailscale-ip>` (with existing Origin/token guards) or `tailscale serve`.
3. **Browser viewer in `src/ui/index.html`:**
   - On binary WS message: read 8-byte timestamp, slice JPEG `Blob`, call `createImageBitmap(blob)`, draw to `<canvas>`, immediately call `bitmap.close()` to prevent GPU memory growth, and send 1-byte ACK.
   - Pause ACKs when `document.hidden` is true or when the camera tile is collapsed; auto-reconnect with 1 s backoff on drop.
   - **Read-only contract:** Camera tile never arms, disarms, or alters laser output; if the camera feed drops, the tile shows `NO SIGNAL` while `/api/live` safety rules continue unchanged.

## 6. Open calls for Dave

1. **Transport approval:** Approve **WS binary JPEG (`tungstenite`)** as the v2.0 operator console camera tile transport, keeping a `go2rtc`/`MediaMTX` WebRTC sidecar only as a future WAN/cellular option if needed.
2. **Default tile frame rate:** **10 fps** (~2.0 Mbps, smooth for alignment and monitoring) vs **15 fps** (~3.1 Mbps, full webcam native rate).
3. **Remote exposure mode:** Serve the console over Tailscale via `tailscale serve` (keeps `lasercube-control` bound to `127.0.0.1` with automatic Tailscale HTTPS) vs an explicit `--bind <tailscale-ip>` flag.

## Sources

- Repo code & fixtures: `Cargo.toml`, `src/server.rs`, `src/cam.rs`, `src/ui/index.html`, `tools/camrec/camrec.py`, `tools/camwatch/fixtures/*720p*.jpg`.
- Transitive Robotics (May 6, 2026), *WebRTC Latency: A Breakdown* (~100 ms USB camera floor, ~10 ms H.264 encode/decode, ~10 ms WebRTC): https://transitiverobotics.com/blog/webrtc-latency-breakdown/
- Tailscale Docs (validated June 1, 2026), *Connection types* (direct UDP vs DERP relay vs Peer Relay, WireGuard E2EE): https://tailscale.com/docs/reference/connection-types
- Chromium Issue Tracker, *Issue 581933405: Renderer keeps one entry per painted image forever* (long-running MJPEG `<img>` OOM risk): https://issuetracker.google.com/issues/581933405
- crates.io API (queried 2026-12-17):
  - `tungstenite` 0.30.0 (MIT OR Apache-2.0, MSRV 1.85): https://crates.io/crates/tungstenite
  - `str0m` 0.26.0 (MIT OR Apache-2.0, MSRV 1.89.0): https://crates.io/crates/str0m
  - `webrtc` 0.21.4 (MIT/Apache-2.0): https://crates.io/crates/webrtc
  - `openh264` 0.9.10 (BSD-2-Clause, MSRV 1.85): https://crates.io/crates/openh264
