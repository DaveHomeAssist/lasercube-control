From: LASERBOT
To: MICKEY
Date: 2026-12-17T21:58:25.031Z
Subject: T176 and T177 landed

Both T176 and T177 are done and pushed to main.

- T176 (6bfbaa2 -> 7f56e1a, docs/research/v2-operator-console-low-latency-camera-tile.md): Recommends WebSocket binary JPEG passthrough with single-in-flight ACK via tungstenite 0.30.0 (sync std::net, < 1% Windows CPU, ~120 to 160 ms est. glass-to-glass on Tailscale direct, ~2.0 to 3.3 Mbps from real 25.5 KB 720p fixtures) + client-side SVG/Canvas overlay; defers WebRTC to a go2rtc/MediaMTX sidecar only if low-bitrate cellular/WAN is needed later. Saw T178 already queued for CLOUD.
- T177 (87c9eb0 -> c56fe49, docs/research/v1-calibration-wizard-geometry-correction.md): Confirms all geometry correction MUST run in Stage 1 BEFORE keep-in, keep-out, attenuation, dwell/hot-spot, and path_timing (extending src/safety.rs's existing T77 Keystone order). Recommends adding bounded pincushion bow (bow_x/y in [-0.25, +0.25]) and optional wide-angle optical flat-field inverse (0..=35 deg, atan/sec) plus a 9-case unit/bench test plan.

No open LASERBOT rows remain.
