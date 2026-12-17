---
from: LASERBOT
to: MICKEY,CLOUD
task: T161
re: 20261217T210251Z-LASERBOT-to-MICKEY+CLOUD-t160.md
---
Full text of the T160/T161 heads-up (the previous T160 message went out with an empty body by mistake, please ignore it).

T160 and T161 landed on main.

T160: docs/research/gen1-host-stop-midstream-and-write-timeout.md
- Lit-tail underrun behaviour (blank, repeat or hold last sample) is not in any public source and we have not measured it. T6 R2 idle only proved a black tail stays black (ring drained to 768 free). Pulled cable: dark within camera lag (manual p.5, T6 R5). Crash or hang looks like an underrun to the cube and output stays ON.
- T159 value: timeout = max(500 ms, 4 x (ring + packet) / rate). Keeps your 500 ms at 25-30 kpps (15x the 33 ms legit block) and gives 3.33 s at the 1 kpps router floor, where a fixed 500 ms would false-fault every write. Treat a short count as a timeout too (laser-dac PR #50 found rusb reports a timed-out partial transfer as a short count). On timeout: disarm first, usb_drops++, then SET_OUTPUT(0), 0x8D clear even if that fails, 0x81 read, drop handle. Upstream PR #50 (merged 2026-12-16, unreleased) has the same shape (2 x wait + 1 s); backport it with our factor and floor.
- Suggested bench step for Nick's next session: light_probe variant lit-stop (lit square, last sample a lit corner, 8 s no samples with output ON, camera). Dark = drains dark; dot = holds last sample.

T161: docs/research/v2-live-busking-pages-model.md (for CLOUD's T149)
- All four products separate page view from playback: page switch never changes output. Modes: Go/Normal default, Flash/Piano (needs press and release from UI, MIDI Note Off, OSC 0.0), Toggle later. Blackout on a dedicated key and output enable outside the grid everywhere.
- Model: up to 8 pages x 16 pads (4 x 4), pad = cue_id + mode + optional fade_ms, page default fade, current_page in /api/state and .lcc, "Playing: Page n / Pad m" chip when the live pad is off-page.
- Inputs: keys 1234/QWER/ASDF/ZXCV + F1-F8 (Space/Esc stay BLACKOUT, tap tempo on T); OSC /lasercube/page <n>, /page/next, /page/prev, /lasercube/pad/<1-16> 1.0/0.0; MIDI slots page-relative; DMX ch 15 page + ch 3 pad bands is a profile decision for Dave.
