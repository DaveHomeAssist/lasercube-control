# Decisions pending (Dave)

Snapshot of every open call, as of main on 2026-12-17. Each section gives the code
behaviour today (file:line), the options, a recommendation and the change each option
needs. Code facts only. Record the choice in the matching TASKS.md row.

| # | Decision | Row | Today | Recommended |
|---|---|---|---|---|
| D1 | Hardware lock while the cube is already live | T143, T195 | ✅ Decided 2026-12-18: B, black out once when a lock appears (Dave asked for the lock to be the deliberate, universal hardware lockout). Done | - |
| D2 | Colour balance floor above the dimmer | T193 | ✅ Decided 2026-12-18: B, clamp (dimmer wins). Done | - |
| D3 | USB auto-reconnect on or off | T47 | ✅ Decided 2026-12-18: B, on (always DISARMED, flap limit 3 in 10 min). Done | - |
| D4 | Burn speed floor | T22 | ✅ Decided 2026-12-18: 0.02 u/s hard floor, SLOW warning below 0.05, Burn-only point rate (`48d566d`). Done | - |
| D5 | Move today's pause into PAUSE.json | T195 | ✅ Done 2026-12-18 as C: PAUSE.json is the only source; the STATUS line and PAUSED file are retired | - |
| D6 | Hatch job time vs the 60 s job limit | (new) | Default hatch job (113 s) is refused at Start | 🟡 B: show the estimate before Start and offer the limit |
| M1 | SVG document model: XML reader | T197 | ✅ Decided 2026-12-20: B, `roxmltree` (licence and version checked at merge). Logged L26 | - |
| M2 | Motion: bake at import vs live evaluation | T202 | ✅ Decided 2026-12-20: A, bake at import. Logged L27 | - |
| M3 | Media library location | T198 | ✅ Decided 2026-12-20: A, per-user app data dir. Logged L28. Open: pull the `.lccz` bundle forward if shows move between machines often (Dave's condition) | - |
| M4 | Assigning media to the pad that is playing | T199 | ✅ Decided 2026-12-20: A, Pending until next fire; badge names what the next fire plays and clears on reassign. Logged L29 | - |
| U1 | Who holds the update signing key | T189 | ✅ Decided 2026-12-22: A, Dave on Mickey signs each release; GitHub never has the key. Logged L40 | - |
| U2 | Automatic update check on or off | T189 | Open. T189 says off. [spec](specs/in-app-updates-v1.md) section 10 | A: on, with a menu switch |
| U3 | Add the `minisign-verify` library | T189 | Open. [spec](specs/in-app-updates-v1.md) section 10 | A: yes (MIT, no dependencies) |
| U4 | Which update phases v1.0 needs | T189 | Open. [spec](specs/in-app-updates-v1.md) section 10 | A: phase 1 only; phases 2 and 3 when ready |
| RC1 | Add the Mediabunny and gifenc libraries for the preview recorder | T283 | Open. [spec](specs/preview-recorder-v1.md) section 9 | Yes (MPL-2.0 and MIT, stored in the repo) |
| PB1 | Ask or simplify right away when an imported file will flicker | T284 | Open. [spec](specs/point-budget-helper-v1.md) section 9 | Ask, with Simplify as the first button |

---

## D1. PAUSED does not black out a cube that is already live

**Decided 2026-12-18: B, made official in T195.** Dave asked (12-18) for the pause to be a deliberate, robust, universal hardware lockout. A lock that appears while ARMED or LASER ON runs the normal hard blackout once (`Blackout: hardware locked (<source>)`), USB stays connected, and ARM / LASER ON stay `423` until `pause clear`. T195 tightened the poll to 250 ms with a 500 ms spec (measured worst 245 ms) and added origin/main locks. C (also disconnect USB) was not taken: the session staying connected keeps `SET_OUTPUT(0)` verifiable and nothing can re-arm while locked anyway. See `docs/SAFETY-AND-WORKFLOW.md` (Hardware lock). The analysis below is the record of what was weighed (line numbers are from 12-17).

**Today**
- `src/server.rs:882` `paused_reason()` reads the pause sources only when `--allow-usb` is on (the simulator is never paused).
- `src/server.rs:894` `refuse_if_paused()` is called on ARM (`src/server.rs:1999`), LASER ON (`src/server.rs:2014`) and inside the LASER ON path (`src/server.rs:590`).
- Nothing polls the pause sources while output is on. If PAUSE.json, the STATUS.md line or the `PAUSED` file appears while LASER ON, output keeps running until someone blacks out. `/api/live` shows `paused` (`src/server.rs:877`), but only as a field.

**Options**

| Option | Behaviour | Code change |
|---|---|---|
| A. Keep as is | Pause blocks new light only; operators black out by hand | None. Document it in `docs/SAFETY-AND-WORKFLOW.md` |
| B. Black out on pause (recommended) | When a pause source first appears while ARMED or LASER ON, one hard blackout plus an event "Blackout: project PAUSED" | In the server tick (next to `tick_burn`, `src/server.rs:991`), check `paused_reason()` every 1 s while armed; on `Some`, call the existing blackout path. Unit test: write PAUSE.json while LASER ON, expect DISARMED within 2 s |
| C. B plus disconnect | As B, then release the USB session so nothing can re-arm until restart | B plus `usb_disconnect` after the blackout; test that ARM stays refused |

**Recommendation:** B. A pause is meant to stop the cube; today it only stops the next arm. The check is a cheap file read once a second, only with `--allow-usb`.

---

## D2. The colour balance floor sits on top of the master dimmer

**Decided 2026-12-18 by Dave: B, clamp after balance (dimmer wins). Implemented in T193.** `ColorBalance::apply_point` now takes the effective dimmer and clamps every channel to it; the amber FLOOR pill is gone and the badge under the dimmer is a neutral note. The analysis below is kept as the record of what was weighed.

**Today**
- `src/safety.rs:1204-1213` applies the master dimmer to `intensity` first.
- `src/safety.rs:1215-1218` then applies per-channel colour balance; `src/safety.rs:377` maps `out = min + (max - min) * in^gamma`.
- So a channel `min` of 0.2 lifts output to at least 20% even with the dimmer at 10%. The dimmer is not a hard cap when any `min > 0` (seen on hardware in T2: lit at 10% with the floor applied).
- DMX, MIDI and audio gains are multiplied into the dimmer (`src/safety.rs:1063-1066`), so they are capped; only the floor escapes.

**Options**

| Option | Behaviour | Code change |
|---|---|---|
| A. Scale the floor by the dimmer (recommended) | `out = dimmer * (min + (max - min) * in^gamma)`; the dimmer becomes a true ceiling, the floor stays proportional | Pass the dimmer into `apply_point` (`src/safety.rs:409`) and multiply after mapping, instead of before. Add a property test: for any balance, peak channel <= dimmer x 65535 |
| B. Clamp after balance | Keep today's mapping, then clamp each channel to `dimmer x 65535` | One `min()` per channel after step 4b. Same property test. Floor gets flattened at low dimmer settings |
| C. Keep as is | Floor can exceed the dimmer | Document it in the UI next to the min sliders |

**Recommendation:** A. It keeps the floor's purpose (diodes that need a minimum drive to lase) and makes "dimmer = maximum" true everywhere.

---

## D3. USB auto-reconnect on or off (T47)

**Decided 2026-12-18: Dave chose B (turn on).** `USB_AUTO_RECONNECT = true`, plus the T153 flap limit (after 3 auto-reconnects in 10 min, a manual Connect is required). The text below is the snapshot the decision was made from.

**Today**
- `src/reconnect.rs:14` `USB_AUTO_RECONNECT = false`. After an unplug, write timeout or read-back fault the engine blacks out and waits for the operator to reconnect.
- The auto path is built and tested: exponential backoff 1 s to 30 s (`src/reconnect.rs:17-18`), wired at `src/server.rs:1135` and `src/server.rs:1228`. A reconnect always disarms, sends `SET_OUTPUT(0)`, checks the `0x81` read-back and never sends `SET_OUTPUT(1)`. Tests in `tests/usb_recovery.rs` (T85, T124).

**Options**

| Option | Behaviour | Code change |
|---|---|---|
| A. Keep off for v1 (recommended) | Operator reconnects by hand after any USB fault | None |
| B. Turn on | Engine reconnects by itself, DISARMED; light still needs ARM, LASER ON and possibly GREEN | Flip `src/reconnect.rs:14` to `true` and delete the compile-time assert at `src/reconnect.rs:85`. Re-run `tests/usb_recovery.rs` |
| C. Runtime toggle | Off by default, a UI / `--usb-auto-reconnect` switch per session | Make the `AtomicBool` at `src/server.rs:116` settable from a CLI flag and `/api/config`; add a UI checkbox |

**Recommendation:** A for v1. Reconnect never re-lights, so B is safe, but the cube's power and cable drops at the venue are not understood yet, and a manual step makes each drop visible. Revisit with C once T57 and the fan/power questions settle.

---

## D4. Burn speed floor (T22)

**Decided 2026-12-18 by Dave: 0.02 units/s hard floor, SLOW warning band 0.02 to 0.05, and a Burn-only point rate (speed / 1e-5, never above the Show rate) so requested speeds are honoured. Implemented in `48d566d`; hardware rate-change check is T192.** The text below is the snapshot taken before the decision.

**Today**
- `src/burn.rs:64` default `speed_units_per_sec: 0.15`; `src/burn.rs:77` allows 0.01 to 2.0.
- `src/svg_path.rs:172` planned step is `(speed / pps).max(1e-5)`. At 25 kpps the floor means every request at or below 0.25 u/s runs at 0.25 u/s. The UI shows 0.15.
- Full analysis: `docs/decisions/P1-P2-options.md` (P2).

**Options**

| Option | Behaviour | Code change |
|---|---|---|
| A. Keep the floor, make the UI honest (recommended) | Default and slider minimum 0.25 u/s at 25 kpps, or show the effective speed beside the slider | `src/burn.rs:64` to 0.25; UI slider min/default; show `planned_speed()` in the Burn panel |
| B. Lower the step floor to 1e-6 | 0.15 runs at 0.15; point count grows as speed drops | `src/svg_path.rs:172`; add a point-count cap; watchdog load test at the minimum speed |
| C. Lower PPS for slow burns | Exact speeds down to 0.01 u/s, same point count | `set_pps` at burn start/stop, restore on stop/abort/blackout; needs a hardware check of lower PPS on fw 3.7 |

**Recommendation:** A. No memory or timing risk, and the operator sees the real speed. Slower heating is still possible with more passes.

---

## D5. Move today's pause into PAUSE.json

**Done 2026-12-18 in T195 as C.** `PAUSE.json` (with an optional one-line `reason`) is the only lock source. Retiring the legacy sources while the cube is locked left no unlocked window: `PAUSE.json` was already `paused: true` on main, and an older build reads the new file the same way. The record below is from 12-17.

**Today**
- `src/pause.rs:78-97` `sources_in()` pauses on any of: `PAUSE.json` with `paused: true` (T97), a STATUS.md first line starting `PAUSED`, or a repo-root `PAUSED` file. The runner also reads origin/main (`src/walkthrough/pause.rs:73-98`).
- Today's pause is the STATUS.md first line only. `PAUSE.json` does not exist on main.
- `lasercube-control pause set --by <name>` writes `PAUSE.json` (`paused`, `set_at`, `set_by`; no reason field, `src/main.rs:75-83`).

**Options**

| Option | Behaviour | Code change |
|---|---|---|
| A. Add PAUSE.json now, keep the STATUS line until the pause is cleared (recommended) | Two sources agree; clearing means removing both | Run `lasercube-control pause set --by DAVE` at the repo root and commit `PAUSE.json`. No code change |
| B. Move fully | PAUSE.json only; STATUS.md first line becomes a plain status line | As A, plus edit the STATUS.md first line in the same commit |
| C. Retire the legacy sources | Only PAUSE.json pauses | Delete the STATUS/`PAUSED` branches at `src/pause.rs:85-95` and their tests; update `tools/nick-pc/update.ps1` summary |

**Recommendation:** A now, C after the pause is cleared. PAUSE.json is machine-readable and names who and when; keeping both during the current pause avoids any window where nothing pauses.

---

## D6. Hatch job time against the 60 s job limit

**Today**
- `src/burn.rs:67` default `max_job_secs: 60`; `src/burn.rs:80` clamps it to 5 to 300; UI slider `src/ui/index.html:791`.
- `src/burn.rs:283-292` `start_burn_planned()` refuses a job whose planned time (passes x pass time + cooldowns) is over the limit (T108). The default SVG with hatch fill plans about 113 s at default settings, so it is refused until the operator raises the limit (T108 evidence).
- The planned time is already in the snapshot as `estimate_secs` (`src/burn.rs:405`).

**Options**

| Option | Behaviour | Code change |
|---|---|---|
| A. Keep as is | Refused with both times in the message; operator raises the limit by hand | None |
| B. Show the estimate before Start (recommended) | Burn panel shows "Planned 113 s / limit 60 s" in amber, with a one-click "Set limit to 120 s" (rounded up, max 300) | UI only: read `burn.estimate_secs`, compare with `config.max_job_secs`, button posts a new `max_job_secs`. UI acceptance check |
| C. Raise the default limit | Default 180 s or 300 s | `src/burn.rs:67` and the UI default; the job watchdog then allows longer unattended runs by default |

**Recommendation:** B. The limit stays an explicit operator choice, but they see the conflict before framing instead of at Start.
