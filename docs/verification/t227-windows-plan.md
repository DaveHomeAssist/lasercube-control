# T227 Windows x64 simulator acceptance plan

Status as of 2026-12-20 is unexecuted. MICKEY owns T227 diagnostics only. CLOUD retains T226 and other RC2 acceptance work. Root cause remains unknown.

## Entry conditions

Use a separately authorized, isolated Windows simulator environment with WebView2 and a build proven to contain this branch's supervisor change. Record the exact commit, executable hashes, Windows and WebView2 versions, display scale and UTC start time. Preserve RC2 and existing logs. Use a new profile and unique evidence folder for each run. No physical devices, real senders, USB enablement, lock changes or external submissions. Stop on uncertain process identity, missing lock, unexpected hardware mode or incomplete isolation.

Confirm simulator mode, locked state and disarmed startup. Capture the supervisor log separately from the engine receipt and previous exit JSON. Verify log capture before testing. Use the same local synthetic animated clip and staging steps for both paths. Record the fixture hash, staged state, shell PID and supervisor PID.

## Compare shutdown paths

1. For the ordinary control, stage the clip in Blind without applying it. Confirm disarmed state. Close to hidden, restore from the Explorer tray, verify the staged clip, hide again and select tray Quit. Expect a clean shutdown, no kill, exit 0 and no leftover process.
2. Run ten independent forced trials numbered F01 through F10. Start fresh each time. Stage the clip as above, confirm disarmed state and close to hidden. Using the authorized harness, terminate only that trial's identified shell. Leave the supervisor and engine to finish. Never terminate the process tree. If a process remains or logs cannot be attributed to one trial, stop and record the incomplete trial.
3. Before each restart preserve the complete logs, receipt and exit record. Track UTC timestamps, heartbeat evidence, stdin EOF, blackout event, receipt flush and drops, child exit, killed flag, safe_off, alarm, exit code and remaining processes. Capture the full `shutdown wait reason=` line with both timeout settings on every trial where emitted. Record absence explicitly for every other run. Clean exits normally have no reason line. A shutdown wait kill without the line is a diagnostic gap. The JSON record does not carry the reason.

| Run | UTC | Staged / disarmed | Exit / killed | Reason line or absent | Flush / drops | Safe-off / alarm | Residual PIDs | Evidence |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Tray Quit | | | | | | | | |
| F01 through F10, one row each | | | | | | | | |

Classify observed predicates as `heartbeat_silence`, `deadline` or `heartbeat_silence_and_deadline`. The combined label does not establish order or causality. Report each outcome count against completed runs. Preserve unexpected exits even if the diagnostic worked. Ten clean trials cannot exclude a race.

## Native acceptance checks for CLOUD

* Select four distinct local fixtures with the native multi-select picker. Record names, order, hashes and imported count. Verify four distinct playable entries. Repeat the prior text-entry method separately and capture any discrepancy.
* Open Diagnostics and save a local report ZIP via the native dialog to a unique path. Verify archive integrity, reviewed fields and screenshot opt-in. Confirm no automatic submission.
* After a captured simulator exit 70, relaunch with its isolated profile and save the startup JSON via the native dialog. Validate the file against the preserved previous exit and timestamp. If no exit 70 is available, record this case as untested. Never fabricate an incident or change a real profile.

Record pass, fail or untested per case with evidence hashes. Keep failures open for review. No field attribution, release approval or hardware acceptance follows from these tests.
