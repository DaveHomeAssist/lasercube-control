# T227 diagnostics (RC2.1 candidate branch `rc2.1-t227`, base RC2 `2c2f2a1`)

Ported to `main` on 2026-12-22 from `03493d4`. `main` has no simulator receipt, so the receipt parts of items 3 and 4 do not apply there: the log line is `exit record flushed in N ms`. The shell also logs `cause=mode_change` for a Mode menu switch.

**The root cause of the T227 exit 70 is UNKNOWN.** This change adds diagnostics only. It is not a fix, changes no safety behaviour, and does not claim the problem is resolved.

## What was observed (RC2, Windows, one forced WebView2 shell teardown)

`internal/exit-70.log` (RC2 Windows build):

```
14:43:37 supervisor: parent gone (supervisor pipe closed (stdin EOF)); shutting down the server
14:43:37 server: Supervisor link lost ... hard blackout, then exit
14:43:37 [event] Watchdog blackout: ... server exits
14:43:38 supervisor: server pid 60852 did not stop within 3000 ms of shutdown (or went silent); killing it
14:43:39 supervisor: not restarting the server ... done: Shutdown; 425 heartbeats ... cube Skipped; exit code 70
```

Log timestamps have 1 s resolution. The kill line is at most ~2 s after the shutdown line, which is shorter than `shutdown_wait` (3000 ms). So the deadline alone does not fit this log; heartbeat silence (`heartbeat_timeout` 1000 ms) does. That is consistent with, not proof of, silence: the old message could not distinguish the two, and no millisecond data was recorded. **Why** the child would go silent or not exit is not established. Twelve headless trials exited 0 in 24-43 ms and did not reproduce it.

## What this change adds (no behaviour change)

Unchanged: `heartbeat_timeout` (1000 ms), `shutdown_wait` (3000 ms), `kill_wait`, forced-kill policy, blackout/disarm/safe_off, exit classification, exit code 70 meaning, all comparisons (silence is strictly `>`, deadline is `>=`). The wait loop's decision moved into the pure function `judge_wait` with the same comparisons.

1. **Wait reason** (`WaitReason`): `exited`, `heartbeat_silence`, `deadline`, `heartbeat_silence_and_deadline`. The old ambiguous "did not stop within N ms (or went silent)" log line is replaced by
   `shutdown wait ended without an exit: reason=<r> waited_ms=<n> since_last_beat_ms=<n|none> heartbeat_timeout_ms=<n> shutdown_wait_ms=<n>; killing it`.
   (Anything grepping the old text must be updated.)
2. **Timeline** (`ShutdownTrace`): in-memory, monotonic (`Instant`) steps, each with ms since the ending was decided and ms since the last heartbeat. Marking is a Vec push: no I/O, no locks, nothing added to the safety path. Steps: `ending_shutdown|ending_child_stopped|ending_fault`, `close_link_start`, `close_link_done`, `child_exit_observed` or `wait_ended_no_exit`, `kill_issued`, `child_exit_observed_after_kill` or `kill_wait_expired`, `final_close_link_done`, `safe_off_start`, `safe_off_end`. In simulator mode `safe_off` is skipped, so `safe_off_start/end` are near-equal.
3. **Exit record** (`last-exit.json`, and the simulator receipt `end` line): additive key `"shutdown"`: `wait_reason`, `wait_elapsed_ms`, `since_last_beat_ms`, `heartbeat_timeout_ms`, `shutdown_wait_ms`, `steps[]`, and `trigger` (`stdin_eof` | `ctrl_c` | `unknown`: which path set the supervisor's shutdown flag first). All existing keys are unchanged; `wait_reason` is `null` when no wait ran (fault ending, or child already gone).
4. **Receipt flush time** is logged after the write (`exit record flushed (receipt N ms, total N ms)`); a record cannot contain its own write time.
5. **Shell side** (`shell/src/engine.rs`): `Engine::shutdown` takes a `ShutdownCause` (`quit_menu`, `session_end`, `loop_destroyed`, `startup_failure`, `headless`) used only for logging. Two lines are appended to `server.log` after the pipe is closed and after the wait: `[shell unix_ms=...] shutdown cause=<c> phase=link_closed|done waited_ms=<n> supervisor_exit=<code|still_running>`. The pipe is closed before any shell log write.

## Tray Quit vs forced teardown: what can and cannot be told apart

- The supervisor only sees stdin EOF in every case, so `trigger` cannot distinguish them.
- A cooperative tray/menu Quit, a Windows session end and a loop-destroyed terminate each write a `[shell ...] shutdown cause=...` line, so they are distinguishable from the shell log.
- A **forced** shell teardown (Task Manager end task, `taskkill /F`, WebView2/host crash, process kill) runs no shell code, so no shell line is written. The signature is: supervisor `trigger=stdin_eof` with **no** matching `[shell ... shutdown cause=...]` line. That is an inference from absence, not a direct observation, and it cannot separate a kill from a crash. If the "forced teardown" in T227 was something else (e.g. the shell's own window destroy path), this will show as a different cause or as the absence; nothing is assumed.
- The child server's own steps (blackout sent, its receipt) are not instrumented here (outside this change's allowed files). `safe_off`/blackout timing in the supervisor is only recorded in USB mode.

## Windows procedure to run next (hardware locked: simulator only, no `--allow-usb`)

Use the RC2.1 candidate build produced from this branch (not the RC2 build, which lacks the diagnostics). The shell removes `last-exit.json` at each start, so copy it out after every trial; `server.log` is appended, so note its length before each trial.

A. **Ordinary tray Quit**, repeat at least 10 times, varying: idle just after start; after 1+ minutes; after using blind/Clip Player staging like the original session.
B. **Forced teardown**, repeat at least 10 times, each of: (1) Task Manager End task on the shell; (2) `taskkill /PID <shell pid> /F`; (3) closing via whatever action reproduced T227 originally (record exactly what).
C. After each trial collect `last-exit.json` and the last ~15 lines of `server.log`, plus the Windows version and WebView2 runtime version once. Record per trial: trial type, `exit`, `killed`, `shutdown.trigger`, `shutdown.wait_reason`, `wait_elapsed_ms`, `since_last_beat_ms`, the step timeline, and the `[shell ...]` line (present/absent).
D. Interpretation (do not over-read): `heartbeat_silence` with a short `wait_elapsed_ms` means the child stopped heartbeating while not exiting; `deadline` means it kept beating for 3 s without exiting; `exited` with exit 0 is normal. If exit 70 recurs, the timeline shows which step stalled. If it never recurs in 20+ trials, say so; that is not a fix either.

## Verification on this branch (macOS, simulator/unit only)

See the commit message and report for exact commands and counts. Not verified: the Windows-only code path (`install_session_end_hook`, `SessionEnd` caller) does not compile on macOS; behaviour under real WebView2 teardown; any real USB/hardware path. No release readiness is claimed.
