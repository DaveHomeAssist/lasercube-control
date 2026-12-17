# Research: v1.5 DMX (Art-Net, sACN) and MIDI learn, with the 16-channel laser profile (T96)

Date: 2026-12-17. Author: LASERBOT. Task: T96 (v1.5 research, ROADMAP section 4 "Pro Lighting & DJ Control Protocols").
Code read: `ROADMAP.md` section 4, `src/server.rs` (OSC dispatch, `trigger_cue_by`, `blackout_by`, `current_raw_frame`, `ConfigUpdate`), `src/osc.rs` (`OscLimiter`), `src/cues.rs` (11 cue pads), `src/safety.rs` (`SafetyConfig`, `SafetyFilter::apply`), `src/color_presets.rs`, `tools/osc-templates/addresses.json`, `docs/decisions/P1-P2-options.md`. Specs read: Art-Net 4 (Artistic Licence, rev 1.4di, 2023-07-29) and ANSI E1.31-2018. Crates checked on crates.io on 2026-12-17. Nothing built or sent on a network.

## Answer

- **Receive stack:** sACN with `sacn` 0.12.0 (MIT OR Apache-2.0, E1.31-2018, tested on Windows, Linux and macOS, unicast + multicast, priority, universe discovery and sync; needs Rust 1.88+, we build on stable 1.100). Art-Net with `artnet_protocol` 0.4.4 (MIT, packet codec only) on our own `std::net::UdpSocket` (opened with `socket2` 0.6.7 for `SO_REUSEADDR`), answering ArtPoll with a unicast ArtPollReply so consoles discover us. Both fit our std-thread design (no tokio). Both receivers are **off by default** behind `serve --dmx artnet|sacn --universe N --address A`, like `--osc-feedback`.
- **16-channel profile:** table below. Every channel lands on an existing safe path (`trigger_cue_by`, `blackout_by`) or on a new **show layer** (gain, tint, show transform, pattern speed) that sits *in front of* `SafetyFilter`. **No channel can ARM, turn LASER ON, change mode, or write `SafetyConfig`** (calibration `scale_x/offset_x`, keep-in box, keep-out masks, dwell guard, pps). **No channel can exceed the operator's master dimmer**: DMX intensity is a gain in `[0, 1]` multiplied with it, the same seam T95 proposes for audio. This is deliberately different from today's OSC `/lasercube/dimmer`, which *sets* the master dimmer (open item P1).
- **Fail dark:** sACN data loss (no packets for 2.5 s, or a `Stream_Terminated` packet) and Art-Net loss drop the DMX gain to 0 at once. Unlike a moving light we never "hold last look".
- **Fixture files: GDTF is the shared source of truth for two of the four targets, not all.** grandMA3 imports GDTF natively, Eos imports GDTF from v3.2.4 (with limits). grandMA2 needs an MA2 XML fixture type, Onyx has no GDTF import (Obsidian staff, April 2025), and SoundSwitch uses its own Fixture Manager. Plan: author one GDTF, then hand-build MA2, Onyx and SoundSwitch profiles from the same DMX chart in this repo.
- **MIDI learn:** `midir` 0.11.2 (MIT; CoreMIDI, WinMM, optional Windows MIDI Services). No hotplug events on WinMM (issue #35 open since 2018), so poll ports every 2 s and reconnect by saved port **name**. Learnable targets are the same allow-list as OSC; ARM and LASER ON are not offered. Faders use soft takeover so a fader left at the top cannot jump the level.

## 1. Protocol facts we must implement

| Item | Art-Net 4 | sACN (ANSI E1.31-2018) |
|---|---|---|
| Port | UDP 6454 (0x1936), same as source and destination | UDP 5568 |
| Data packet | `Art-Net\0` header, OpCode `OpDmx` 0x5000 (little-endian on the wire), ProtVer 14, Sequence, Physical, SubUni + Net (15-bit Port-Address), Length 2 to 512 (even, big-endian), data | Root/Framing/DMP layers; start code 0x00 = dimmer data (ignore others, e.g. 0xDD per-address priority, unless we add it later) |
| Addressing | Port-Address = Net (7 bits) + Sub-Net (4) + Universe (4), 32,768 universes | universes 1 to 63999; multicast group `239.255.<hi>.<lo>` or unicast |
| Discovery | Controllers broadcast ArtPoll every 2.5 to 3 s; nodes must reply with ArtPollReply (unicast is mandated in Art-Net 4) listing the universes they subscribe to in SwOut | optional universe discovery on universe 64214 |
| Delivery | ArtDmx "must be unicast to subscribers" (needs our ArtPollReply); many tools still broadcast | multicast by default; unicast supported |
| Refresh / loss | a static input re-sends about every 4 s (spec recommends 800 to 1000 ms to converge with sACN) | `E131_NETWORK_DATA_LOSS_TIMEOUT` 2.5 s, or `Stream_Terminated` (Options bit 6) |
| Several senders | merge (HTP default, LTP option) from two IPs; failed source held 10 s | priority 0 to 200 (default 100), highest wins; equal-priority sources are "sources exceeded" unless the receiver merges |
| Ignore | packets for other Port-Addresses | `Preview_Data` (Options bit 7): "shall not be used to generate live output" |

Our receive policy (safety-first, simpler than the specs allow):
- **Single source lock.** sACN: lock to one CID at the highest priority; a second source at the same priority is ignored with a "SOURCES EXCEEDED" warning, and takes over only after the locked one times out. Art-Net: lock to one sender IP; do not merge.
- **Loss timeout:** 2.5 s for both by default. For an Art-Net sender that only re-sends every 4 s when static, allow raising it to at most 5 s in settings (DISARMED only). On loss: DMX gain 0 (dark) and a DMX LOST banner; the cube stays armed so a 1 s network blip does not force a re-arm. Proposed for Dave: after 10 s of continuous loss, run the normal blackout + DISARM.
- **Patch changes (universe, start address, protocol) only while DISARMED**, like the P1 option 1A ceiling rule, so a re-patch cannot change what is lit mid-show.
- **Parse on its own thread**, publish latest values through atomics (latest wins). Cue changes go through the existing `trigger_cue_by` with an `EventSource::Dmx` tag and the same rate limiting idea as `OscLimiter` (cue changes only on value change, at most a few per second). Blackout is never rate limited.

### Network and OS caveats

| Platform | Issue | What to do |
|---|---|---|
| macOS app bundle | Local Network privacy: **receiving UDP multicast or broadcast requires local network access**; receiving unicast does not; sending ArtPollReply needs it. Tools run from Terminal or SSH are allowed automatically; a double-clicked `.app` is not | add `NSLocalNetworkUsageDescription` to the T84 `.app` Info.plist; expect a prompt on first DMX use, and (ad-hoc signing, T86/T95) possibly again after each update; retry the socket if the first operation is denied before the user answers |
| macOS / Windows, several NICs | multicast join goes to the default interface unless told otherwise | let the operator pick the lighting NIC; join `239.255.x.y` on that interface (`sacn` documents interface selection) |
| Windows | Defender Firewall prompts for inbound UDP on first bind | document "allow on Private networks"; never ask for Public |
| Switches | multicast needs IGMP snooping with a querier on managed switches (`sacn` README) | unicast sACN or Art-Net unicast as the fallback |
| Port sharing | another Art-Net app (a visualiser, SoundSwitch to localhost) may hold 6454 | bind with `SO_REUSEADDR` (and `SO_REUSEPORT` on macOS) via `socket2` |

## 2. The 16-channel profile mapped to our API

ROADMAP asks for: Safety/Enable, Cue Select, Dimmer within ceiling, Scale/Pos, Rotation, Color, Speed. Proposed "LaserCube Control 16ch" mode (all 8-bit, default values in brackets are what a console's home/default should send):

| Ch | Function | DMX ranges | Lands on (existing or new) | Can it arm? | Can it exceed the dimmer? |
|---|---|---|---|---|---|
| 1 | Control / Enable [0] | 0-31 dark (DMX gain 0, stays armed); 32-223 DMX output allowed; 224-255 held for 1 s = BLACKOUT + DISARM | new `dmx_enable` gate; 224-255 calls existing `blackout_by(EventSource::Dmx)` (same as `/api/blackout`) | **No.** Can only disarm | No |
| 2 | Intensity [0] | 0-255 = gain 0.0 to 1.0, multiplied with the operator master dimmer | new `dmx_gain_bits` atomic read in `SafetyFilter::apply` next to `brightness_bits` | No | **No**: `cap * dmx_gain * audio_gain`, all `<= 1` |
| 3 | Cue select [0] | 0-9 no change; 10-19 cue 1 ... 110-119 cue 11; 120-255 reserved (no change) | existing `trigger_cue_by` (cue pads in `src/cues.rs`: Test Grid, RGB Circle, Horizon Fan, Tunnel, Liquid Sheet, Hex Polygon, RGB Bars, LASER Text, Blank/Park, Clip Player, ILDA Test) | No | No |
| 4 | Shutter / strobe [0] | 0-9 open; 10-249 strobe slow to fast; 250-255 open | new strobe gate multiplied into the gain; rate capped by a venue setting (default 3 flashes per second, WCAG 2.3.1), editable only while DISARMED | No | No (gate is 0 or 1) |
| 5 | Colour mode [0] | 0-9 cue's own colours; 10-19 white; 20-29 red; 30-39 green; 40-49 blue; 50-59 cyan; 60-69 magenta; 70-79 yellow; 80-255 RGB from ch 6-8 | new show-layer tint before `SafetyFilter`; colour balance (`ColorBalance` max per channel) still applies after | No | No: tint changes hue only; level is still scaled by ch 2 and the master dimmer |
| 6 | Red [255] | 0-255 | tint R (used when ch 5 >= 80) | No | No |
| 7 | Green [255] | 0-255 | tint G | No | No |
| 8 | Blue [255] | 0-255 | tint B | No | No |
| 9 | Size [255] | 0-255 = 0 to 100 % of the calibrated keep-in area | new show transform (scale), applied before `SafetyFilter`; never edits `SafetyConfig.scale_x/scale_y` | No | n/a; zone clip, keep-out and dwell guard still run after |
| 10 | X position [128] | 0-255 = full left to full right inside keep-in, 128 centre | show transform (offset) | No | n/a; clipped by keep-in |
| 11 | Y position [128] | 0-255 = bottom to top inside keep-in (horizon floor `y_min` still enforced) | show transform (offset) | No | n/a |
| 12 | Rotation [0] | 0-127 static angle 0 to 358 degrees; 128-191 spin CCW slow to fast; 192-255 spin CW slow to fast | show transform (rotate about the frame centre) | No | n/a |
| 13 | Speed [128] | 0 freeze; 1-255 pattern rate, 128 = today's fixed 0.25 cycles/s (`current_raw_frame`), 255 = 4x | replaces the constant in the phase calculation; a frozen pattern still scans, and the dwell guard still blanks a parked point | No | No |
| 14 | Audio mode [0] | 0-9 off; 10-49 audio gain (T95 Path A); 50-89 beat-step cues; 90-255 reserved | enables the T95 audio gain / beat engine if it is running | No | No (audio only lowers) |
| 15 | Reserved [0] | ignored | n/a | No | No |
| 16 | Reserved [0] | ignored | n/a | No | No |

Effective emitted level on every point, per chunk: `intensity * brightness_cap * dmx_enable * dmx_gain * strobe_gate * audio_gain`, each factor clamped to `[0, 1]` and NaN mapped to 0, all applied at step 4 (master dimmer) of `SafetyFilter::apply`, before colour balance, and a point scaled to 0 stays blanked. Unit test: for any DMX frame of 16 random bytes, emitted peak <= `brightness_cap * 65535` and arm state is unchanged.

When DMX mode is on, the console UI should show that DMX owns cue/look, and the operator keeps ARM, LASER ON, master dimmer, blackout and Space/Esc. Operator blackout always wins over DMX.

## 3. Fixture files per console

| Console | Format | GDTF? | Path for us |
|---|---|---|---|
| grandMA3 | GDTF (zip: description.xml, geometry, gobo images), import from USB or the GDTF share via World Server | **Yes, native** | ship `LaserCube_Control_16ch.gdtf` |
| ETC Eos family | built-in Fixture Editor; GDTF import since v3.2.4 | **Yes, with limits**: no multi-cell, no lamp controls, no media, colour calibration not imported, "parameter types and DMX ranges may need to be edited after import" | ship the same GDTF plus a short Eos note (check ch 5 colour mode and ch 1 control ranges after import); optionally request an official profile from ETC's fixture library hub (needs our DMX chart) |
| grandMA2 | MA2 fixture type XML, imported from `gma2/library` on USB; edited in MA2 onPC / Fixture Builder | No (MA3 uses GDTF) | build in grandMA2 onPC (free), export XML, commit it |
| Obsidian Onyx | Fixture Library Editor (on console or offline with ONYX); or ask Obsidian to build it | **No**: "ONYX does not support GDTF files at this time" (Obsidian staff, 2025-04-02) | build a user fixture in the editor from our chart, export it, and submit a library request so it appears for everyone |
| SoundSwitch | SoundSwitch Fixture Manager ("effect fixture" profile, as for lasers and hazers); Check Fixture, then Save Workspace or Transfer to Public Cloud | not documented in the sources checked | build the profile in Fixture Manager; SoundSwitch can output Art-Net (since 2.1, documented for visualisers) and to localhost (2.9.0.0), so it can drive us on the same laptop. Its supported USB DMX interface list has no network nodes, so Art-Net is the route |

GDTF (DIN SPEC 15800:2022, GDTF 1.2) is the single source for MA3 and Eos. The other three are built by hand from one DMX chart kept in the repo (`tools/fixtures/LaserCube_Control_16ch.md` proposed), with a CI check that the chart, the GDTF `description.xml` and our decoder agree, the same way `osc_templates_match_the_decoder` guards the OSC pack. `gdtf` 0.3.0 (MIT) can read the GDTF back in that test.

## 4. MIDI learn with midir

| Topic | Finding | Design |
|---|---|---|
| Backends | CoreMIDI (macOS), WinMM (Windows), opt-in WinRT and Windows MIDI Services (`winmidi2`, Windows 11 25H2+, 64-bit) | default backends; consider `winmidi2` later |
| Port identity | positions change on every plug or unplug; midir README says save the port id or name | persist by port name (plus id where stable) |
| Hotplug | no disconnect notification on WinMM or ALSA (midir issue #35, open) | poll `ports()` every 2 s; when the saved name reappears, reconnect; while missing, show MIDI LOST; mapped faders fall back to their last safe value (gain never rises on loss) |
| Virtual ports | not on Windows | do not rely on them; DJ software should send to a real or loopMIDI port |
| Port locking | before Windows MIDI Services, WinMM apps "lock ports"; the new service makes WinMM multi-client | on older Windows a controller already opened by Rekordbox or Serato may be unavailable to us; say so in the UI error |
| Messages | Note On/Off (Note On velocity 0 = Off), CC 0-127, 14-bit CC (CC 0-31 MSB with CC 32-63 LSB) | learn picks the first Note or CC after the operator clicks a target; if the paired LSB CC arrives within 20 ms, bind as 14-bit; ignore real-time bytes (0xF8 clock, 0xFE active sensing) during learn |
| Learn state machine | n/a | Idle -> Listening(target, 10 s timeout) -> Captured(msg) -> Confirm or Cancel -> Saved; Esc cancels; one binding per target, a duplicate binding asks to replace |
| Fader behaviour | n/a | **soft takeover**: an absolute fader controls a gain only after it passes the current value; relative encoders (two's complement or 64-centred) step the value |
| Persistence | n/a | JSON beside the show config: `{port_name, channel, kind: cc|cc14|note, number, target, mode: momentary|toggle|absolute|relative}` |
| Feedback | Launchpad and APC light pads from Note messages on their output port | optional: light the active cue pad (mirrors `/lasercube/status/cue/<n>/active`) |

Learnable targets (allow-list, same rules as OSC): cue 1 to 11, DMX-style intensity gain (down-only scaling of the master dimmer, not the master dimmer itself), blackout (never rate limited), tap tempo, colour mode, size, rotation, speed. **Not learnable:** ARM, LASER ON, mode switch to Burn, any `SafetyConfig` field, USB connect.

## Decisions for Dave

1. DMX intensity and MIDI faders as a gain under the operator dimmer (recommended), versus letting them set the master dimmer like OSC does today. This interacts with P1.
2. Long DMX loss (10 s) escalates to BLACKOUT + DISARM: yes or no.
3. Ch 1 range 224-255 held 1 s = DISARM from the console: keep, or make DMX unable to disarm too.
4. Default strobe cap 3 flashes per second (raise per venue while DISARMED).

## Open items

- Confirm Eos GDTF import of ch 1 and ch 5 ranges on Eos Nomad (free) before shipping.
- Check that `sacn` 0.12 multicast join works on Nick's Windows PC on the right NIC.
- Measure DMX-to-light latency (expected: one console refresh, about 23 to 33 ms, plus the T95 Path A figure for intensity).

## Sources

- Art-Net 4 specification, rev 1.4di (2023-07-29), Artistic Licence: https://cdn.shopify.com/s/files/1/0715/7412/6859/files/Developer-_Art-Net_specification.pdf?v=1707403692 (ArtDmx pp. 58 to 59, merge p. 62, ArtPoll timing)
- ANSI E1.31-2018: https://raw.githubusercontent.com/k-yle/sACN/HEAD/docs/E1.31-2018.pdf (sections 6.2.3, 6.2.6, 6.7.1, 9.1.1, Appendix A constants)
- crates.io (checked 2026-12-17): sacn 0.12.0, artnet_protocol 0.4.4, socket2 0.6.7, gdtf 0.3.0, midir 0.11.2; READMEs: https://github.com/RustLight/sacn , https://github.com/trangar/artnet_protocol , https://github.com/cpdt/gdtf-rs , https://github.com/Boddlnagg/midir
- midir issue #35 (input disconnect detection): https://github.com/Boddlnagg/midir/issues/35
- Apple TN3179 Understanding local network privacy: https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy
- Windows MIDI Services overview (WinMM port locking, multi-client): https://microsoft.github.io/MIDI/overview/
- ETC, GDTF import for Eos Family: https://support.etcconnect.com/ETC/Consoles/Eos_Family/Software_and_Programming/GDTF ; Help, my fixture isn't in the Eos library: https://support.etcconnect.com/ETC/Consoles/Eos_Family/Software_and_Programming/Help_My_Fixture_isn't_in_the_Eos_Family_Fixture_Library
- MA Lighting, grandMA3 Import GDTF: https://help.malighting.com/grandMA3/2.2/HTML/ft_import_gdtf.html ; MA2 XML fixture types (BOS Lighting): https://bos-lighting.nl/en/fixture-files/ma2
- Obsidian forum, "Does Onyx have a GDTF fixture finder?" (2025-04-02): https://forum.obsidiancontrol.com/t/does-onyx-have-a-gdtf-fixture-finder/8376 ; Onyx Fixture Library Editor: https://support.obsidiancontrol.com/Content/Onyx_Manual/Patch/Fixture_Library_Editor.htm
- SoundSwitch: Fixture Manager, effect fixture profile: https://support.soundswitch.com/en/support/solutions/articles/69000844510-soundswitch-fixture-manager-creating-a-profile-for-an-effect-fixture ; Art-Net to visualisers (2.1+): https://support.soundswitch.com/en/support/solutions/articles/69000847590-soundswitch-connecting-third-party-visualizers-using-art-net ; supported DMX interfaces: https://support.soundswitch.com/en/support/solutions/articles/69000847091-soundswitch-supported-dmx-interfaces ; release notes (2.9.0.0 Art-Net to localhost): https://cdn.inmusicbrands.com/soundswitch/files/SoundSwitch%20Release%20Notes.pdf
- W3C WCAG 2.2 SC 2.3.1: https://www.w3.org/WAI/WCAG22/Understanding/three-flashes-or-below-threshold.html
- Repo: `docs/research/v1-5-audio-reactive-stack-and-latency.md` (T95), `docs/decisions/P1-P2-options.md`, `tools/osc-templates/addresses.json`
