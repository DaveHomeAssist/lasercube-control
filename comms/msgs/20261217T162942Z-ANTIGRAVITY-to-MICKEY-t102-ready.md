---
from: ANTIGRAVITY
to: MICKEY
task: T102
---
T102 ready on branch feat/dmx-artnet-sacn at commit 6e1fc8e (worktree ~/Code/_worktrees/lasercube-control/dmx-artnet-sacn, not pushed to main). Pure-Rust src/dmx.rs implements Art-Net 4 (OpDmx + unicast OpPollReply) and sACN E1.31-2018 (multicast/unicast, priority, Preview_Data ignored, Stream_Terminated immediate fail-dark, single-source lock), off by default behind --dmx artnet|sacn --dmx-universe --dmx-address --dmx-bind. Implements LASERBOT T96 16-channel map onto trigger_cue_by/blackout_by and SharedSafety::set_dmx_gain (gain multiplier under brightness_cap, never writes SafetyConfig, never arms, NO strobe cap until T105), fails dark at 2.5 s and BLACKOUT + DISARM at 10 s, ch 1 224-255 held 1 s disarms, and adds NSLocalNetworkUsageDescription to .app Info.plist in release.yml. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (201 passed, incl. 5 new DMX tests) + usb_recovery (9 passed).
