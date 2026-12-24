# DMX Fixture Profiles (LaserCube Control 16ch, v1.5)

These fixture profiles match the 16-channel DMX decoder in `src/dmx.rs` (Art-Net 4 and sACN E1.31-2018).
`tests/dmx_fixtures.rs` validates `LaserCube_Control_16ch.gdtf`, `description.xml`, and `LaserCube_Control_16ch_MA2.xml` against `src/dmx.rs` in CI so the files cannot drift from the engine.

Turn DMX on in the console: click **DMX** in the status bar, pick the protocol, universe, address and network, then **Apply**. Channels 5 to 14 are read but not applied yet, and 15 is not used. Channel 16 is the show timeline's GO and BACK: park it at 0 and send 15 or 25 from a button, because a fader passes through GO on its way to BACK. The same page downloads these fixture files.

## Safety rules

- **DMX can never ARM or turn LASER ON.** Arming stays strictly in the local operator console (`1. ARM -> 2. LASER ON`) after the physical hardware order (keys ON, E-stop OUT, two white flashes, GREEN once).
- **Intensity is a down-only gain under the operator master dimmer.** Channel 2 (`0-255`) multiplies the master dimmer in `SafetyFilter::apply`; it never writes `SafetyConfig` and never exceeds the operator dimmer.
- **Fail dark:** 2.5 s of signal loss (or sACN `Stream_Terminated`) drops DMX gain to `0.0` at once; 10 s of continuous loss triggers `BLACKOUT + DISARM`.

## 16-Channel Map

| Ch | Function | Default | DMX Ranges |
| --- | --- | --- | --- |
| 1 | Control / Enable | 0 | `0-31` Dark (stays armed); `32-223` DMX output allowed; `224-255` held 1 s = BLACKOUT + DISARM |
| 2 | Intensity (Gain) | 0 | `0-255` = `0%` to `100%` of the operator master dimmer |
| 3 | Cue Select | 0 | `0-9` No change; `10-19` Cue 1 Test Grid; `20-29` Cue 2 RGB Circle; `30-39` Cue 3 Horizon Fan; `40-49` Cue 4 Tunnel; `50-59` Cue 5 Liquid Sheet; `60-69` Cue 6 Hex Polygon; `70-79` Cue 7 RGB Bars; `80-89` Cue 8 LASER Text; `90-99` Cue 9 Blank/Park; `100-109` Cue 10 Clip Player; `110-119` Cue 11 ILDA Test; `120-255` Reserved |
| 4 | Shutter / Strobe | 0 | `0-9` Open; `10-249` Strobe slow to fast (1 to 25 Hz); `250-255` Open |
| 5 | Colour Mode | 0 | `0-9` Cue default; `10-19` White; `20-29` Red; `30-39` Green; `40-49` Blue; `50-59` Cyan; `60-69` Magenta; `70-79` Yellow; `80-255` RGB tint from Ch 6-8 |
| 6 | Red Tint | 255 | `0-255` (active when Ch 5 >= 80) |
| 7 | Green Tint | 255 | `0-255` (active when Ch 5 >= 80) |
| 8 | Blue Tint | 255 | `0-255` (active when Ch 5 >= 80) |
| 9 | Size | 255 | `0-255` = `0%` to `100%` inside the keep-in zone |
| 10 | X Position | 128 | `0-255` (`128` centre) |
| 11 | Y Position | 128 | `0-255` (`128` centre; horizon floor still enforced) |
| 12 | Rotation | 0 | `0-127` Static angle 0 to 358 deg; `128-191` Spin CCW; `192-255` Spin CW |
| 13 | Speed | 128 | `0` Freeze; `1-255` Pattern rate (`128` = 1.0x, `255` = 4.0x) |
| 14 | Audio Mode | 0 | `0-9` Off; `10-49` Audio gain; `50-89` Beat-step cues; `90-255` Reserved |
| 15 | Reserved 1 | 0 | Ignored |
| 16 | Timeline GO / BACK | 0 | `0-9` Idle; `10-19` GO; `20-29` BACK; `30-255` Idle. Edge-triggered. Never arms. GO shares the cue rate limit |

## Console Import Notes

### grandMA3 (GDTF 1.2 native)
- Copy `LaserCube_Control_16ch.gdtf` to a USB drive under `grandMA3/shared/lib_fixture_types/user/` and import via **Patch > Fixture Types > Import**.

### ETC Eos Family (v3.2.4+, GDTF import)
- Import `LaserCube_Control_16ch.gdtf` in **Patch > Fixtures > Import GDTF**.
- Verify Channel 1 (`Control1`) and Channel 5 (`ColorMacro1`) range labels after import, as Eos GDTF import can flatten custom ranges on some builds.

### grandMA2 (XML)
- Copy `LaserCube_Control_16ch_MA2.xml` to `gma2/library/` on a USB drive and import in **Setup > Patch & Fixture Schedule > Fixture Types > Import**.

### Obsidian Onyx (manual fixture editor)
- Onyx does not import GDTF files. In the Onyx **Fixture Library Editor**, create a new 16-channel fixture using the table above (8-bit channels, defaults `[0, 0, 0, 0, 0, 255, 255, 255, 255, 128, 128, 0, 128, 0, 0, 0]`).

### SoundSwitch (Fixture Manager, Art-Net)
- In **SoundSwitch Fixture Manager**, create a 16-channel **Effect Fixture** profile matching the table above.
- Output Art-Net to the machine running `lasercube-control serve --dmx artnet --dmx-universe 0 --dmx-address 1` (or `127.0.0.1` when SoundSwitch runs on the same laptop).
