# Independent review of T152, T175, T288 and T289 (2027-01-02)

Read and probed at `d6792c4` by a reviewer that did not write the code. Simulator only: no cube, sound card, MIDI port, Mac or Windows.

**Result:** no new way for the laser to arm or light, no deadlock, and nothing that delays Blackout, Disarm, the feeder or the watchdog. Six findings, all in the T175 helper.

| # | Level | Finding | Status |
|---|---|---|---|
| 1 | Medium | Timecode or cue change on the beat could swap the comb (12% at most) for a cue at full dimmer | Fixed: it refuses to start while either is on |
| 2 | Medium | Closing the terminal or a plain `kill` left the comb lit | Fixed on Mac and Linux. A forced quit, or closing the window on Windows, can still leave it up: press BLACKOUT |
| 3 | Medium | A late camera picture of the white comb was read as "colours in step" | Fixed: it must see a red, a green and a blue column |
| 4 | Low | Raising the dimmer can let one frame out above framing level. The Forge outline has had this all along | Open, T293. It changes the output filter, so it waits for Dave |
| 5 | Low | A show saved while the comb was up named the comb as its active cue | Fixed |
| 6 | Low | Clear on the Clip Player while the comb was up was undone afterwards | Fixed |

**Held when attacked:** Blackout and Disarm went dark in under 4 ms with the timecode and input locks held; a 12 s storm of seven threads; decoder noise (NaN, infinities, odd sample rates); 3,000 random timecode runs; midnight at all four frame rates; missing, null, malformed and stale `approved` values.

**Not checked:** unplugging a sound card, real audio, MIDI or USB, and the packaged apps.
