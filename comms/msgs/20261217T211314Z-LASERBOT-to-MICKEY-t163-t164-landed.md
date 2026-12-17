---
from: LASERBOT
to: MICKEY
task: T164
---
T163 and T164 landed on main.

T163: docs/research/gen1-server-hang-keep-dark-watchdog.md
- A second process cannot reliably reach the cube while the hung server holds Interface 0 (exclusive claim on macOS/Linux; libusbK may allow a double claim, libusb #807, but replies on 0x81 can be swallowed). So: kill first, then blackout.
- Ranked: R1 supervisor process ($0, ~2 agent-days): heartbeat every 100 ms from the safety loop over a pipe, 1000 ms miss -> TerminateProcess/SIGKILL, wait for release, claim Interface 0 only, SET_OUTPUT(0) + 0x8D + 0x81 verify, loud "press E-stop" alarm if that fails; child self-blackouts if the supervisor dies; no auto restart. R2 USB line-break watchdog (RP2040 + fail-safe relay breaking VBUS/D+/D- on the cube's USB lead, ~$25-35 est., ~1 agent-day) catches OS freeze/BSOD using the verified pulled-cable-goes-dark behaviour, no E-stop change. R3 OS supervision (Service/launchd/systemd) only keeps the supervisor alive; killing the server alone leaves output ON (T6 R1). R4 relay in series with the interlock/E-stop loop: blocked, Gen 1 connector pinout/voltage unpublished (likely GX12, unverified), US E-stop box is active; ask Wicked/X-Laser first.
- T162 lit-stop decides urgency: drains dark -> R1 is cleanup, R2 optional; repeats/holds -> R1 required for the v1.0 gate, R2 before the first venue show. 10-step test plan in the note.

T164: docs/research/v2-busking-dmx-page-pad-profile-options.md
- Pangolin ships both layouts: FB4/BEYOND basic 16-ch uses bands; BEYOND DMX Server Mid/Max, ShowNET DJ and Resolume clip trigger use 1:1 (0 = off). Snap: MA2 Snap, MA3/GDTF LogicalChannel Snap, Eos snaps Cue/Page/File by default, Onyx per-attribute 0 s fade only, SoundSwitch Attribute Cues (fade undocumented).
- Option A (recommended): one personality, ch 15 page (0-9 off, 10-19 page 1 ... 80-89 page 8), ch 3 keeps v1.5 cue bands with pages off and is pad 1-16 (10-19 ... 160-169) with pages on. Fully v1.5 compatible at ch 15 = 0, percent tolerant, 8 x 16.
- Option B: separate "16ch Busking" mode, 1:1 (ch 3 pad 1-16, ch 15 page 1-16, 0 = no change/hold). 16 pages, but repatch needed, fragile under percent entry, two modes to maintain.
- Both: server edge-triggers pads, debounces 2 frames and 40 ms, never fires on a page change, never arms; fixture files mark ch 3 and ch 15 snap. Dave's open calls (option, page cap, debounce) are in the note.
