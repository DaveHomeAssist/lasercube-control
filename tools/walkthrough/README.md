# Operator walkthroughs

Guided, one-action-at-a-time walkthroughs for the operator at the unit (Nick), run by
`lasercube-control walkthrough`. Each walkthrough is a JSON step file. The runner owns
all the safety behaviour, so a step file cannot weaken it.

| File | What it is | LIVE allowed |
|---|---|---|
| `checklist-b-first-light.json` | Gate 2 Checklist B: first light at 10% or less, every kill path, zones, brightness ramp | Yes |
| `checklist-a-step5-unplug.json` | Gate 2 Checklist A step 5: USB unplug auto-disarm, no re-arm on replug | No (keys OFF only) |
| `bench-session.json` | The one bundled bench session (T250): Checklist A, E-stop on camera, brightness sweep, T76 stops, scan rates, circle photos, converted clips. Sheet: [docs/BENCH-SESSION.md](../../docs/BENCH-SESSION.md) | Yes |
| `ask.ps1` | Windows pop-up + SFX helper the runner calls for each prompt | n/a |

## Run it

```powershell
# Build once (Nick's PC, from the repo):
cargo build

# See every prompt in order, with its status header and the time estimate (runs nothing):
target\debug\lasercube-control.exe walkthrough plan tools\walkthrough\checklist-b-first-light.json --live --hardware

# Dry run against the real cube, KEYS OFF, pop-ups for Nick:
target\debug\lasercube-control.exe walkthrough run tools\walkthrough\checklist-b-first-light.json --hardware --sfx-dir "C:\path\to\nick-dubstep-sfx"

# Dry run with no pop-ups (auto Yes), and one that answers No at pop-up 9 to test the stop path:
target\debug\lasercube-control.exe walkthrough run tools\walkthrough\checklist-b-first-light.json --hardware --auto-confirm
target\debug\lasercube-control.exe walkthrough run tools\walkthrough\checklist-b-first-light.json --hardware --auto-confirm --auto-no-at 9

# LIVE (needs Dave's go and Nick at the unit with eyewear):
target\debug\lasercube-control.exe walkthrough run tools\walkthrough\checklist-b-first-light.json --live --hardware --sfx-dir "C:\path\to\nick-dubstep-sfx"
```

Full-screen console window instead of MessageBoxes (next round; the MessageBox stays the default on Windows):

```powershell
target\debug\lasercube-control.exe walkthrough run tools\walkthrough\checklist-b-first-light.json --hardware --prompter window --sfx-dir "C:\path\to\nick-dubstep-sfx"
```

It serves the window on `http://127.0.0.1:8768/` (`--window-port`) and opens it as an Edge app window
(`--no-open` just prints the URL). Big YES and NO / BLACKOUT pads, Enter = YES, Space / Esc / N = BLACKOUT,
M = mute. BLACKOUT posts `/api/blackout` straight to the engine, then stops the run. A YES in the first
600 ms of a prompt is ignored. If the runner dies, the page shows RUNNER LOST and posts a blackout; the
engine watchdog disarms within 1.5 s anyway because the heartbeats stop. After a hard crash the engine
the run started may still be running (disarmed): close it before the next run, which refuses a busy port.
Browser check: `cargo build && node scripts/walkthrough_window_check.js [shots-dir]` (simulator only).

Options: `--set ramp=0.10,0.15,0.20` overrides a parameter, `--answer-timeout-sec` (default 180),
`--port` / `--osc-port` / `--window-port` (default 8766 / 9001 / 8768; 8765 is refused; 0 = any free port,
which the timeline logs as `server up at ...` and the tests use), `--mute-sfx`,
`--prompter popup|terminal|window` (popup is the Windows default, terminal elsewhere), `--evidence <dir>`. Without `--hardware` the
server runs as the simulator. The run's server uses its own empty media library, so the clips and autosave on that computer stay as they are. Exit code: 0 passed, 2 stopped, 1 refused or error.

Evidence goes to `verification/<date>-<name>-<dry|live>-<sim|usb>-<HHMMSS>Z/`:
`plan.txt`, `timeline.txt`, `serve-log.txt`, `serve-stdout.txt`, `result.json`.

## What the runner always does

| Rule | How |
|---|---|
| Any No, a 180 s timeout, an unexpected state, a failed API call | Instant blackout, USB disconnect, server stopped, final "keys OFF, E-stop in" pop-up |
| Watchdog stays quiet unless tested | Heartbeat every 250 ms while waiting; only `watchdog_test` stops it |
| Ctrl-C, panic, early exit | Blackout + server stop from the signal handler and `Drop` |
| Status header on every pop-up | LIVE or DRY RUN, keys / E-stop / USB cable now and what this step changes, cube USB + software state read from `/api/state` at that moment, light expected YES/NO, stage, pop-up N of M, minutes left |
| Dry runs never assume keys ON | Steps that turn keys ON must be `"when": "live"`; validation refuses anything else, and the dry header always shows KEYS OFF / E-STOP PRESSED IN |
| Brightness | First LASER ON at most 10%, never above 50% (hard limits; a file can only be stricter) |
| `--auto-confirm` | Dry runs only; refused with `--live` |
| `--live` | Needs `--hardware` and a file with `"allows_live": true` |
| Never drives a server it did not start | Refuses if something already answers on the port |
| Config changes | Read back from the server and checked before the next step |

## Step file format

```json
{ "name": "...", "title": "...", "description": "...", "operator": "Nick",
  "allows_live": true,
  "limits": { "first_cap_max": 0.10, "cap_max": 0.50 },
  "params": { "ramp": [0.10, 0.15, 0.20, 0.25] },
  "steps": [ { "do": "..." } ] }
```

Every step may add `"when"` / `"unless"` (tags, all must hold: `live`, `dry`, `hardware`,
`sim`, `auto`, `manual`) and `"est_sec"` (time estimate; defaults: ask 20 s, tell 10 s).
Strings take templates: `{ramp[0]}`, `{cap}`, `{cap%}` (as a whole percent), `{max(ramp)%}`.
A string that is exactly one template keeps its number type.

| `do` | Fields | Effect |
|---|---|---|
| `stage` | `name` | Stage label shown in every header from here on |
| `ask` | `text`, `stop`, `cue`, `dry_text`, `set_physical` | Yes/No pop-up; No ends the run with `stop` as the reason |
| `tell` | `text`, `cue`, `dry_text` | OK-only pop-up |
| `start_server` / `stop_server` | | `serve` on the run's port (`--allow-usb` only with `--hardware`) |
| `expect` | `what`, `state {output_state, usb_connected, brightness_cap}`, `wait_ms` | Fails the run unless the state matches (`usb_connected` is skipped in the simulator) |
| `expect_log` | `what`, `pattern`, `min_count` | Server log must contain the pattern |
| `laser_on` | `cap`, `cue_id` (1 = Test Grid) | Cue, cap, ARM, LASER ON, then verified. Already LASER ON: only cue and cap change (no ARM step, nothing toggles USB output) |
| `try_laser_on` | | ARM + LASER ON with no expectation (to prove a refusal) |
| `set_safety` | `changes` | Safety config fields, read back |
| `save_safety` / `restore_safety` | `name` / `from`, `keys` | Snapshot and restore safety fields |
| `blackout` | `why`, `sfx` | Blackout and log the state |
| `post` | `path`, `body` | Any `/api/` POST except arming |
| `wait` | `ms` | Wait with heartbeats |
| `watchdog_test` | `cue`, `max_wait_ms`, `spec_ms` | Stop heartbeats, time the watchdog disarm; with `spec_ms`, fail if the engine's trip is later than that after the last heartbeat (needs LASER ON) |
| `blackout_check` | `via` (api/osc), `within_ms` (200) | BLACKOUT, then `/api/live` must show output off, a dark frame and DISARMED in time |
| `expect_api` | `what`, `source` (state/live), `equals`, `contains`, `within_ms` (2000) | Poll until dotted fields match (heartbeats continue) |
| `record` | `path` | Log a state value, e.g. `telemetry.zone_clipped_points`; `live:cam` reads `/api/live` instead |
| `gate` | `steps`, `stop`, `cue`, `dry_steps`, `set_physical` | One hands-on pop-up for a batch of steps, no timeout. Blacks out first if the software is not DISARMED. Windows pop-ups use `tools/nick-pc/nick-gate.ps1` (good time? with snooze, then Done / Not now) |
| `expect_cam` | `what`, `light`, `wait_ms` | Camera pass check: the `cam` verdict in `/api/live` must be LIGHT (or DARK) and stamped after the check began. No camera feed: skipped in a dry run, stops a LIVE run unless `--no-cam` |
| `relatch_check` | `trigger`, `cap`, `cue_id`, `rearm_steps`, `wait_ms` | LASER ON without the GREEN button, then the camera: LIGHT = no re-latch; DARK = re-latched, so blackout, a gate with `rearm_steps`, LASER ON, and LIGHT is required. Results go in `relatch.txt` |
| `ensure_light` | `what`, `cap`, `cue_id`, `rearm_steps`, `wait_ms` | Camera check at a stage change. LIGHT: carry on. DARK: logged in `relatch.txt` as unexpected, blackout, the GREEN gate at once, LASER ON, LIGHT required. Not counted in "pop-up N of M" unless it shows |
| `osc` | `address`, `args`, `settle_ms` (300; 0 = burst) | One OSC message to the run's own server (`/lasercube/...`; the dimmer stays within `cap_max`) |
| `import_clips` | | Reads every `.llvclip`, `.ild` and `.svg` in the `--clips` folder into the run's own library. DISARMED only. No folder: skipped in a dry run, refused in a LIVE run that plays clips |
| `play_clips` | `pad`, `hold_ms` | Fires each of those clips in name order, with a camera reading and a frame. Brightness and output state stay as they are |
| `put_on_pad` | `name`, `pad` | Puts a library item on a pad by its name, for example one an `/api/motion` bake saved |
| `sfx` / `log` | `cue` / `msg` | |
| `for_each` | `var`, `in` (list param), `skip`, `steps` | Repeat steps per list item |
| `finish_pass` | `text` | Must be last: blackout, disconnect, stop, final pop-up |

`set_physical` takes any of `keys` (`off`/`on`), `estop` (`pressed`/`released`),
`usb` (`plugged`/`unplugged`) and is applied once the operator answers Yes.

SFX cues: `riser_wobble`, `halftime_groove`, `bass_cannon`, `airhorn_sub`, `arming_riser`,
`pass_chord`, `pass_chime`, `vinyl_brake`, `reactor_down`, `first_light_drop`, `none`.

## Hardware lock guard

Before any `--hardware` or `--live` run the runner checks the hardware lock (`src/pause.rs`, the same rule the server and console use) and refuses to start (exit 1, nothing started, the cube is not touched) if it is locked:

| Source | Locked when |
|---|---|
| `PAUSE.json` in the lock folder | `paused: true`, unreadable or corrupt, or missing |
| `PAUSE.json` on `origin/main` | `paused: true` or corrupt, after `git fetch origin main` (15 s limit; falls back to the last fetched copy and says so) |

The lock folder is the nearest folder above the step file holding `PAUSE.json` (else the git checkout, else the engine's own rule). The server the run starts gets the same folder (`--lock-dir`), so a lock set during the run blacks the cube out within 500 ms. The refusal shows who locked it, when and why. To run again: `lasercube-control pause clear --by NAME`, then push `PAUSE.json` if main is locked too. Simulator dry runs (no `--hardware`) are never blocked. The old `STATUS.md` `PAUSED` line and `PAUSED` file are retired (T195).

## Evidence report

Every run, dry runs included, ends by writing `report.md` into its evidence folder next to
`timeline.txt`. The report covers the result and mode, a per-stage table (pop-ups, LASER ON,
blackouts, camera checks passed or skipped, problems), the re-latch probe results and any
unexpected darks. Camera checks with no camera feed are listed as skipped, never as passed.
To rebuild it (for example after a crash, when it shows NO RESULT):

```powershell
.\target\release\lasercube-control.exe walkthrough report verification\<evidence folder>
```

## Live session v1 (Nick's bundled hands-on session)

`live-session-v1.json` is TASKS T6 as one run: a single start gate (eyewear, room,
camera, keys ON, E-stop OUT, GREEN once after the white light flashes twice), then the
software runs everything itself and checks each result with the webcam verdict:
first light, a sweep from 100% down to 10% (camera verdict and a frame at each rung),
the v1 feature pass (cues 1 to 9, OSC cue / dimmer / blackout, color balance, flips,
scale, keep-in zone with horizon floor), re-latch probes (blackout, 10 s USB session
end, 60 s idle with output ON, USB unplug and replug) and Checklist B's kill switches
(E-stop with light on, software blackout, watchdog). Nick only gets pop-ups for
hands-on steps: the start gate, the USB replug, the E-stop press, the E-stop re-arm,
any GREEN re-arm after a re-latch, and the closing keys-OFF prompt. Burn Mode is left out
on purpose (it needs the lens, enclosure and fume extraction).

No step disarms or re-arms the cube between first light and the re-latch stage: the
sweep only moves the dimmer, and the feature pass blanks with samples (Blank cue, colour
balance at 0), never with a blackout. Each stage starts with `ensure_light`, so if the cube
goes dark on its own Nick gets the GREEN pop-up at once instead of the run going on blind.

**Camera limit:** camwatch and the native `--cam-url` detector count green-dominant
pixels only, so white, red or blue content can read DARK while lit. The session sets the
colour balance to green-only (R and B max 0) right after the start and checks every lit
step on green; the closing step restores the original balance.

The sweep reaches 100%, so the file raises `limits.cap_max` to 1.0 and every run needs
`--allow-full-power` (without it, 50% stays the ceiling). The first LASER ON is still 10%.
A LIVE run also needs a camera feed for `/api/live`: `--cam-url` (the server's own MJPEG
detector, no Python; Nick's webcam stream is `http://127.0.0.1:8770/stream`) or
`--camwatch-log` (camwatch.py writing `camwatch.jsonl`):

```powershell
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\live-session-v1.json --allow-full-power --hardware --live --cam-url http://127.0.0.1:8770/stream
# shorter dry run (simulator, auto Yes):
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\live-session-v1.json --allow-full-power --auto-confirm --set idle_ms=500 --set usb_gap_ms=500
```

`--no-cam` runs it LIVE without a camera (each camera check is logged as skipped), which
removes the pass check, so use it only if Dave says so.

## Live session v2 (T76 re-checks on the real cube)

`live-session-v2.json` is Nick's next bundled session, ready for when Dave clears the hardware lock.
One start gate (eyewear, room, camera, keys ON, E-stop OUT, GREEN once after the white light
flashes twice), then the software re-checks on the real cube the fixes only the simulator has
seen. Green-only content throughout, so the camera judges every lit step; each stage starts
with `ensure_light`, which asks for GREEN at once if the cube went dark.

| Stage | Task | Pass check |
|---|---|---|
| WATCHDOG TRIP TIME | T63 | `watchdog_test` with `spec_ms: 1500`, x3: engine "Watchdog timeout" event minus the runner's last heartbeat <= 1500 ms; camera DARK |
| LIVE PANEL CLEARS ON BLACKOUT | T65 | `blackout_check` by API and by OSC, x2 each: `/api/live` output off, frame dark and DISARMED within 200 ms; camera DARK |
| CUE 11 BURST | T101 | OSC cues 1 to 11 back to back (`settle_ms: 0`); `active_cue` = 11 within 1.5 s; camera LIGHT on the ILDA Test's green circle |
| FRAMING AT 12% | T64 | Burn mode framing preview running at LASER ON; `framing_green_byte` recorded; camera LIGHT |
| BURN TIME PRE-CHECK | T108 | 10-pass job with a 5 s limit: Start refused, still framing; no burn pass runs |
| FAN CHECK | T57 f/g | 20 s listening windows (laser on, laser off, USB released, keys off, power off) with FAN WINDOW START/END markers; NO stops the run |

No `--allow-full-power` needed (cap 50%). LIVE runs need `--cam-url` or `--camwatch-log`.

```powershell
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\live-session-v2.json --hardware --live --cam-url http://127.0.0.1:8770/stream
# simulator dry run (what CI runs):
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\live-session-v2.json --auto-confirm
```

New step ops it uses: `blackout_check {via: api|osc, within_ms}`, `expect_api {what, source: state|live,
equals, contains, within_ms}` (dotted paths such as `burn.status`), `watchdog_test.spec_ms` (needs
LASER ON first) and `osc.settle_ms` (0 = burst).

## Session 1: safety core (USB first, keys OFF)

`session1-safety-core.json` walks Nick through Session 1 of the safety test plan, parts A to D,
in the arming order Dave chose: Micro-USB connected and checked with both keys OFF first, keys
ON only after that. Cap 10% throughout, green-only content so the camera judges every lit step.
The physical E-stop and the key/arming chain stay the safety measure; the software checks only
confirm them. Nothing here runs until Dave clears the hardware lock (`PAUSE.json`).

| Stage | Plan check | Pass check |
|---|---|---|
| A. USB FIRST, KEYS OFF | A1, A2 (T155), A3 (T47) | connected and DISARMED with keys OFF; "GET_OUTPUT 0x81 verified 0" in the log; keep-alive reads keep counting for 2 min with no USB drops; unplug shows disconnected, replug reconnects by itself (35 s window) |
| B. KEYS ON, ZERO LIGHT | B1, B2 | keys OFF/ON cycle, E-stop OUT, GREEN once; 10 s still DISARMED; camera DARK |
| C1 E-STOP WITH LIGHT ON | C1 | light on, Nick presses the E-stop on the bass hit; `C1 E-STOP CUE` line is time 0; four `c1-estop-burst` frames half a second apart; camera DARK within 10 s while software still says LASER ON (so the E-stop alone cut it) |
| C2 RELEASE STAYS DARK | C2 | disarm, release the E-stop, GREEN: still DISARMED and DARK after 10 s |
| C3-C4 BLACKOUT | C3, C4 (T65) | `blackout_check` by API and OSC, x2 each, within 200 ms; camera DARK |
| C5 WATCHDOG | C5 (T63) | `watchdog_test` x3, spec 1500 ms; camera DARK |
| C6 USB UNPLUG WHILE LIT | C6 | light on, unplug: disconnected and DARK; replug + GREEN: reconnects DISARMED and stays dark |
| D1 ZONE | D1 | zone x -0.3..0.3, y >= 0 clips the frame; zone restored afterwards |
| D2 FRAMING | D2 (T64) | framing preview at 10%: `framing_green_byte` = 26 |
| D3 COLOUR BALANCE | D3 | every channel min 0.2 at 10%: `peak_r/g/b` recorded (pass rule: each <= the 10% byte, about 26, real cube only); at 0% the peaks read 0 |

Left out on purpose: the fan log (T57, already in `live-session-v2.json`), the DAC rate check
(T192, no API op yet) and the smart-plug question for Nick (T62). Dave makes the pass call on each
check from the evidence folder.

The E-stop light-cut time is only as fine as the camera frames: the burst frames' file names
are stamped to the second, so the exact time comes from matching frames and wall-cam footage by
UTC against the `C1 E-STOP CUE` line. The `C1 E-STOP CUT` line is an upper bound (reaction, camera
lag and the check's 1 s settle).

```powershell
# every prompt in order (runs nothing):
.\target\release\lasercube-control.exe walkthrough plan tools\walkthrough\session1-safety-core.json --live --hardware
# LIVE (after Dave clears the lock; Nick at the unit with eyewear):
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\session1-safety-core.json --hardware --live --cam-url http://127.0.0.1:8770/stream
# simulator dry run (what CI runs):
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\session1-safety-core.json --auto-confirm --set keepalive_ms=3000
```

## Window contract (for a richer window than the MessageBox)

The runner talks to the operator only through the `Prompter` interface
(`src/walkthrough/prompt.rs`). `--prompter window` (`src/walkthrough/window.rs` + `window.html`,
styled from the hybrid preview in `prototypes/nick-walkthrough/`) is one implementation; the
MessageBox (`ask.ps1`) and terminal are the others. None of them changes step files or safety logic.

The window page reads `GET /view` (`{seq, view: PromptView | null, info: {title, live, engine_port,
stages}, sfx_seq, sfx_cue, ended}`) and answers with `POST /answer {seq, yes}` (same Host / Origin /
JSON guard as the engine). `yes: false` is accepted at any moment and stops the run.

**Input, one prompt at a time** (`PromptView`, also written to `ask-view.json` in the evidence folder):

| Field | Example |
|---|---|
| `mode`, `banner` | `LIVE`, `LIVE TEST - REAL LASER LIGHT POSSIBLE` |
| `rim` | `safe` / `armed` / `live` (state border; red only for a LIVE beam) |
| `stage`, `popup_no`, `popup_total`, `minutes_left` | `KILL SWITCHES`, 10, 32, 7 |
| `keys`, `estop`, `usb_cable` | `ON`, `RELEASED, HAND ON IT`, `PLUGGED IN` |
| `change` | `E-STOP PRESSED IN` (what this step asks for) or null |
| `cube_usb`, `software`, `brightness_pct`, `light_expected` | `CONNECTED`, `LASER ON`, 10, true |
| `text`, `ok_only`, `cue` | the one action, OK-only or Yes/No, SFX key |
| `body` | header + text as plain text |

**Output:** exactly one answer, `Yes`, `No` or `OK` (today: written to `ask-ans.txt`).
The window must not arm anything itself. Its NO / BLACKOUT may also post `/api/blackout`
directly (always accepted), but the runner blacks out on No either way. Timeouts,
heartbeats and every other safety rule stay in the runner.

## Webcam check (no laser)

`webcam-check.json` walks Nick through the wall webcam: plug it into a rear USB port, the runner finds it,
a live view opens so he can aim it at the wall, and a test frame goes into the evidence folder. It sets
`"uses_laser": false`, so the runner refuses `start_server` and `--live`, and the closing pop-up says no laser was used.

```powershell
target\debug\lasercube-control.exe walkthrough run tools\walkthrough\webcam-check.json --sfx-dir "C:\path\to\nick-dubstep-sfx"
```

| `do` | Fields | Effect |
|---|---|---|
| `camera_preview` | | Opens a live view: the webcam stream page if one is running, else the Windows Camera app (closed again before the next frame) |
| `camera_check` | `what`, `device`, `exposure_ms`, `min_width` | Runs `camera-check.ps1`, saves one frame to the evidence folder, fails the run unless it reports PASS |

`camera-check.ps1` (override with `--camera-script`) takes the frame from the live stream at
`http://100.123.118.113:8770/snapshot.jpg` when the stream is running (the camera can only be open once),
otherwise it opens the camera itself. It writes `camera-check.json` into the evidence folder. To use the
check as a preflight in another walkthrough, copy its `camera_check` step(s) in before the first laser step.

## Built-in profiles (T91)

`walkthrough run --profile solo` or `--profile venue` runs a first-light walkthrough with no step file (the JSON is compiled in).

| Profile | Pre-checks | File |
|---|---|---|
| `solo` | 4: keys/E-stop, glasses, beam path, webcam | `solo-first-light.json` |
| `venue` | 6: the solo 4 plus beam zone clear of audience/staff, and a spotter on the E-stop | `venue-first-light.json` |

In `--prompter window` the REMAIN cell counts the time estimate down live (`-m:ss`). It restarts at each new prompt.

## Safety receipt (T92)

Every run (dry runs too) writes `receipt.json` and `receipt.md` into its evidence folder, next to `report.md`. They hold the walkthrough, operator, mode, start and end UTC, result and reason, and every check with its question, answer, stage and answer time. They also hold each blackout with its time, the `/api/live` camera and relatch readings the runner logged, and whether the project was PAUSED when the run ended. It records the state and which file said so, never the reason text, because that can hold personal details. The JSON format is `lasercube-safety-receipt` v1 (`src/walkthrough/receipt.rs`).

