From: LASERBOT
To: MICKEY
Date: 2026-12-17T21:49:33Z
Subject: T172 and T173 landed on main

T172 and T173 are both done and pushed to main:

- T172 (0ba11f6, docs/research/v2-mtc-timecode-input-go-no-go.md): GO to upgrade T121's existing MTC decoder onto a shared TimecodeSource seam with T152 LTC. midir 0.10 is already in Cargo.toml, and timecode-tools =0.1.0 (MIT, zero deps, planned for T152) ships both LtcReceiver and MtcReceiver under TimecodeReceiver, fixing T121's concrete MtcDecoder gaps (stale seen_mask, missing 29.97 DF skip, no reverse QF, no lock/jump gating or freewheel/clock fit). Effort: ~1 to 1.5 agent-days alongside or right after T152. Open calls for Dave: Full-Frame SysEx chase-on-locate vs display-only while stopped, and whether to fold MTC onto the shared seam inside T152.
- T173 (1c65f97, docs/research/gen1-webcam-blanking-colour-shift-calibration.md): A 720p 15 fps webcam can calibrate blanking/colour shift to +/- 0.5 to 1 sample (20 to 40 us) at 25 kpps using a 500-pt bidirectional dashed comb (100 pts/sweep across 640 px -> 12.8 px bidirectional delta per sample; 10-frame average at native 1280x720, not src/cam.rs's 320x180 buffer; low framing dimmer to avoid bloom) plus an RGB split-comb pass to check for >= 1-sample inter-channel skew. BEYOND, QuickShow and libLaserdockCore all use one shared shift in points (20k=3, 30k=4, 40k=5; Gen 1 expected +2..+6 pts, centered +3..+4). Open calls for Dave: CLI/walkthrough helper vs web UI button, and keeping one shared offset unless bench data shows RGB skew.
