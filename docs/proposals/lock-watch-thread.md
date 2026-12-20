# Proposal: hardware-lock check on its own thread (lock watch)

Status: 🟠 Proposed, not approved. Branch `claude/project-thread-2bji0o`, not merged.
Switch: `LOCK_WATCH_THREAD = false` (`src/server.rs:97`), so `serve` behaves exactly as main does today.
Scope: simulator and mock-USB tests only. No cube was connected or armed. No safety limit changed.

## 1. How the lock works today (main `b37072d`)

| Piece | Where | Behaviour |
|---|---|---|
| Lock source | `src/pause.rs:203` `local_sources()` | `PAUSE.json` with `paused: true` locks; missing or unreadable also locks (fail-safe) |
| Remote lock | `src/server.rs:1964` `spawn_origin_lock_watcher()` | Re-reads `origin/main:PAUSE.json` every 20 s; if the fetch fails the verdict is "unknown; not locking" (`src/server.rs:1972`) |
| Refuse new light | `src/server.rs` `refuse_if_paused()` on ARM and LASER ON | HTTP 423; simulator never locked |
| Black out a live cube | `src/server.rs:1138` `check_pause_blackout()` | Reads the sources at most every `PAUSE_POLL` (250 ms) while ARMED or LASER ON with `--allow-usb`; then the normal hard blackout (SET_OUTPUT(0), multi-DAC hard cut), USB stays connected |
| Where that check runs | `src/server.rs:1719`, step 1b of `feeder_tick()` | **Only** inside the feeder thread |
| Spec | `src/server.rs:88` `LOCK_BLACKOUT_SPEC` | 500 ms from lock to DISARMED; measured by `t195_lock_detection_latency_is_bounded_with_the_real_feeder` |

The heartbeat watchdog was deliberately given its own thread (`src/server.rs:2071` `spawn_watchdog`, atomic disarm first at `src/server.rs:668`) "so a feeder stalled on `inner` or `usb` cannot delay the 1.5 s auto-blackout". The lock check did not get the same treatment.

## 2. The gap

If the feeder thread hangs (stuck USB write, deadlock, slow file read inside the feeder), no later lock is ever seen: the engine stays LASER ON and keeps refusing nothing that is already lit.

- Shown by `lock_watch_gap_today_a_hung_feeder_never_sees_a_new_lock` (`src/usb_output.rs:2522`): feeder hung, `PAUSE.json` written, still LASER ON after 1.5 s, no blackout event.
- What exists already: with `serve --supervised` (opt-in, `docs/OPERATOR.md` section 9) a hung feeder stops its beats and the supervisor blacks out and exits. Without `--supervised`, nothing covers this case.
- **Unknown (hardware):** what the cube emits when the host stops feeding samples while output is still enabled (dark on ring-buffer underrun, or holding the last point). Not testable from here; it decides how serious the gap is on the real unit.

## 3. Proposed change

| Part | Where on the branch | What it does |
|---|---|---|
| `lock_watch_pass()` | `src/server.rs:1172` | Same rules as the feeder check (USB only, live only, shared `PAUSE_POLL` rate limit, same sources). Difference: calls the atomic `safety.disarm()` **before** taking any lock, then the normal `blackout_by` hard blackout. Event: `Blackout: hardware locked (<source>) · was LASER ON · lock watch` |
| `spawn_lock_watch()` | `src/server.rs:2064` | Thread waking every 25 ms (`LOCK_WATCH_TICK`) to run the pass |
| Wiring | `src/server.rs:2691` | `if LOCK_WATCH_THREAD && allow_usb { spawn_lock_watch(..) }`. Off today |

Kept the same on purpose: the feeder's own check (unchanged), the 250 ms poll, the 500 ms spec, the fail-safe file rules, the origin/main behaviour, USB stays connected, nothing ever arms or raises brightness.

Why a separate thread and not the 10 ms watchdog thread: the lock check reads a file; a slow disk must not delay the heartbeat watchdog.

## 4. Tests on the branch (simulator + mock USB)

| Test (`src/usb_output.rs`) | Proves | Result |
|---|---|---|
| `lock_watch_gap_today_a_hung_feeder_never_sees_a_new_lock` | The gap is real today | 🟢 |
| `lock_watch_blacks_out_within_spec_while_the_feeder_is_hung` | DISARMED within 500 ms (26 ms measured), SET_OUTPUT(0) sent, USB connected, one event | 🟢 |
| `lock_watch_disarms_before_waiting_on_a_held_usb_lock` | Software blank lands while `usb` is held; hard cut follows when free | 🟢 |
| `lock_watch_treats_unreadable_or_missing_lock_files_as_locked` | Corrupt or deleted `PAUSE.json` blacks out | 🟢 |
| `lock_watch_ignores_the_simulator_and_disarmed_engines` | Simulator and DISARMED untouched; one read per poll | 🟢 |

All 5 passed 10 runs in a row with 4 busy CPU threads. Full `cargo test` and `cargo clippy --all-targets -D warnings` results are in the branch commit message.

## 5. What needs a decision before this goes further

| # | Question | Options | Recommendation |
|---|---|---|---|
| Q1 | Turn the lock watch on? | A. Leave off (today). B. Flip `LOCK_WATCH_THREAD` to `true` and merge | 🟡 B, after the review; the change is one line and fully reversible |
| Q2 | Recorded decisions | `docs/DECISIONS-PENDING.md` on main marks D1 to D5 as decided on 2026-12-18 and built (T143, T193, T195, T47, T22). Confirm those records, or say which to reopen | Dave confirms |
| Q3 | Remote lock fails open | When `origin/main` can't be fetched the remote verdict is "unknown; not locking" (local `PAUSE.json` still applies). Keep, or treat unknown as locked while `--allow-usb`? | ⚪ Ref: keep. Fail-closed would lock the cube whenever the network drops |
| Q4 | Cube behaviour when samples stop | Hardware check with keys OFF only once PAUSED clears and Dave allows it | Not run |
