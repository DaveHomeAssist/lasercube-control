# OSC templates: Companion (Stream Deck XL), QLab, Millumin

Every address here is listed in [`addresses.json`](addresses.json). The test `osc_templates_match_the_decoder` (in `src/osc.rs`) checks that file against the engine's decoder, so this page cannot drift from the code.

## Safety lockouts (read first)

- **OSC can never ARM or turn LASER ON.** No such address exists. Arming is the operator console's two steps only (1. ARM, 2. LASER ON), after the hardware order: keys ON, E-stop OUT, wait for the white light to flash twice, then GREEN once.
- **Cues only pick the pattern.** Firing a cue while DISARMED changes what will draw, not whether light comes out.
- **`/lasercube/mode` always disarms** before it switches Show and Burn.
- **`/lasercube/blackout` always works**, from any state: the laser goes dark and the console stays ARMED, so LASER ON in the console relights it.
- **`/lasercube/disarm` always works**, from any state: blackout plus DISARM, so the console needs ARM, then LASER ON.
- **Status feedback is read-only.** Everything under `/lasercube/status/` is ignored as a command, so a feedback loop can't fire anything.
- The engine listens on UDP port `9000` by default (change it in the console: click **OSC** in the status bar). Status feedback is off until you add a target on that page, under **Send status to**. `--osc-port` and `--osc-feedback HOST:PORT` do the same for one session.

## Commands

| Address | Argument | Effect |
| --- | --- | --- |
| `/lasercube/blackout` | none | Instant blackout: laser off, stays ARMED |
| `/lasercube/disarm` | none | Blackout and DISARM |
| `/lasercube/cue/1` … `/lasercube/cue/11` | none | Select cue pad 1 to 11 (10 = Clip Player, 11 = ILDA Test) |
| `/lasercube/dimmer` | float `0.0`–`1.0`, or int `0`–`100` | Master dimmer |
| `/lasercube/mode` | string `show` or `burn` | Switch mode (disarms first) |
| `/lasercube/tap` | none | Tap tempo (v1.5 groundwork): sets the BPM clock in `/api/state` only, never changes output; limited to 5 taps/s |

Cue pads: 1 Test Grid · 2 RGB Circle · 3 Horizon Fan · 4 Tunnel · 5 Liquid Sheet · 6 Hex Polygon · 7 RGB Bars · 8 LASER Text · 9 Blank / Park · 10 Clip Player · 11 ILDA Test.

## Bitfocus Companion, Stream Deck XL page (8 × 4)

1. Add a **Generic OSC** connection: target host `127.0.0.1` (or the engine's machine), target port `9000`. To light the keys, add `127.0.0.1` port `12321` under **Send status to** in Laser Live, then turn on **Listen for feedback** on port `12321`.
2. Build one page with this layout. Each button's press action is the connection's **Send message without arguments** (cues, blackout), **Send float** (dimmer) or **Send string** (mode) action.

```
        col 1        col 2        col 3        col 4        col 5        col 6        col 7        col 8
row 1   CUE 1        CUE 2        CUE 3        CUE 4        CUE 5        DIM 10%      DIM 25%      BLACKOUT
        Test Grid    RGB Circle   Horizon Fan  Tunnel       Liquid Sh.   f 0.10       f 0.25       (red)
row 2   CUE 6        CUE 7        CUE 8        CUE 9        CUE 10       DIM 50%      DIM 100%     BLACKOUT
        Hex Polygon  RGB Bars     LASER Text   Blank/Park   Clip Player  f 0.50       f 1.00       (red)
row 3   MODE SHOW    MODE BURN    CUE 11       (spare)      (spare)      DIM 0%       (spare)      BLACKOUT
        s show       s burn       ILDA Test                              f 0.00                    (red)
row 4   STATE        DIMMER       USB          WATCHDOG     LAST EVENT   (spare)      (spare)      BLACKOUT
        feedback     feedback     feedback     feedback     feedback                               (red)
```

- **BLACKOUT** fills the whole right column so it is always under a finger. Make it red; nothing else is red.
- **Cue button feedback:** `/lasercube/status/cue/<n>/active` = `1` lights the pad. `/lasercube/status/cue/<n>/label` can set its text.
- **Row 4 status buttons** show `/lasercube/status/state`, `/lasercube/status/dimmer_pct`, `/lasercube/status/usb`, `/lasercube/status/watchdog` and `/lasercube/status/event` as button text. Optionally colour the STATE button amber on `/lasercube/status/armed` = `1` and red on `/lasercube/status/laser_on` = `1`.
- There is deliberately **no ARM or LASER ON button**.

This page is a build sheet, not an importable `.companionconfig`: Companion's export schema changes between versions, and a file that hasn't been imported into a real Companion would be a guess. Once the page is built, export it from Companion and commit it here as `companion-streamdeck-xl.companionconfig`.

## QLab (Network cues)

1. In **Workspace Settings → Network**, add a patch: destination `127.0.0.1`, port `9000`, type OSC.
2. Add a **Network cue** for each command, set to that patch, with the OSC message typed in exactly, for example `/lasercube/cue/4`, `/lasercube/dimmer 0.25`, `/lasercube/mode "show"`, `/lasercube/blackout`.
3. Put a `/lasercube/blackout` Network cue on a hotkey (for example Esc) in every workspace that drives the laser, and make `/lasercube/disarm` the last cue of the show.

## Millumin

1. **Interactions → OSC**: add an output device at `127.0.0.1`, port `9000`.
2. Attach **Send OSC** actions to columns or layers with the same messages as QLab (`/lasercube/cue/<n>`, `/lasercube/dimmer <float>`, `/lasercube/mode <string>`, `/lasercube/blackout`).
3. Map a keyboard key to `/lasercube/blackout`.

## Check it against the simulator

```bash
cargo run -- serve --port 8799 --osc-port 9799
python3 tools/osc-templates/osc_fire_check.py --port 8799 --osc-port 9799
```

The script refuses the show ports and any engine with USB output enabled. It arms the simulator through the console API (OSC can't), then fires every command in `addresses.json` and checks each one through `/api/state`: blackout leaves it ARMED and dark, disarm disarms, each cue becomes active, the dimmer reads back, mode switches and stays disarmed, and the engine is never left armed by OSC.
