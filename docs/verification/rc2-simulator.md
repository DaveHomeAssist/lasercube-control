# RC2 simulator acceptance, 2026-12-20

Windows candidate `8a740c17c409`, SHA-256 `409b231d45f4eba36cb38ccac55e8a2bcd25983cbe251dec363bafe34de0ef79`. This is a private validation candidate. Hardware stayed locked. No physical output was tested.

## Source and task reconciliation

The base is GitHub main `314a3cf`, including T73 and `53ed024` for live cue preservation. The local default checkout was behind. The isolated branch incorporates `067f004`, then `8457763` for media and reporting, `073f869` for simulator receipts and attachments, and `8a740c1` for stale polls and nonblocking Discard. The RC1 archive e6541b0 plus simulator and display patches supplied the media changes. The other worktrees were left intact.

* T73 still describes a walkthrough. The heading now says Last verification. Previous engine session comes from the supervisor record. A clean exit is distinct from a successful walkthrough.
* T168 remains open. The native supervised simulator writes a JSONL receipt under the logs directory in verification/sim-<session-start-ms>.jsonl. It contains the startup safety snapshot, selected typed events, dropped-record count on a completed flush and a supervisor ending. Bounded queue and best-effort flush. This does not implement receipts on every server path or establish complete safety audit coverage.
* T196–T208 remain separately tracked. This candidate restores the RC1 sequence, SVG and preview behavior. The imported SVG reader uses src/svg_xml.rs. T197 specifies roxmltree, license checks and golden comparisons before merge. Reconcile that difference before merging this branch. No T209 bench run. Video T210–T223 belongs to other branches.
* Reports are local downloads. The selected fields and optional re-encoded PNG are visible before saving. Raw engine logs and full safety configuration are excluded from the ZIP. A previous-engine exit 70 also offers a standalone JSON summary at startup. The operator must review free text and screenshots for personal information.

## Reproduction

Use a clean, dedicated simulator with no USB flag. Build both packages from their locked manifests. Use Playwright/Chromium for the browser runs. The following checks require only loopback ports and simulator or fake transports.

~~~sh
cargo build --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
cargo test --locked --offline --no-fail-fast -- --skip locked_engine_refuses_light_and_lock_while_armed_blacks_out --skip deleted_lock_file_counts_as_locked_and_env_var_sets_the_folder --skip pause_status_reports_the_lock_file_and_state
cargo test --locked --offline --manifest-path shell/Cargo.toml
cargo test --locked --offline --test media_picker_ui -- --ignored
python3 scripts/rc2_receipt.py
RC2_ACCEPTANCE=1 node scripts/ui_acceptance.js
node scripts/rc2_soak.cjs
~~~

The main Rust run passed 482 checks. Three cases in tests/hardware_lock.rs were filtered because that suite can enable USB. The ignored Playwright media test passed separately. Shell tests passed 12/12. Clippy passed. The extended UI run passed 129/129, including 20 transitions, 30 seconds of staging, Discard, no implicit re-arm, blackout preservation, Unicode report round-trip and opt-in screenshot CRC verification. A prior iteration timed out during rapid re-entry. The final tests synchronize with engine responses and rendered state. The controlled hang produced exit 70 and the normal receipt recorded exit 0.

## Windows evidence and unresolved issues

The exact extracted ZIP passed ten native self-tests with normal exits and receipts, 24 SVG playback, Once blank, 50-frame draw-on, 20 simulated API transitions and Apply after blackout. Private WebView2 checks passed three simulated Apply actions, Diagnostics visibility, two-file selection and animated frame advancement, minimize, restore and close-to-hidden. A four-file text entry in the native dialog yielded three entries. The cause is unconfirmed. The first Diagnostics automation action used the wrong accessibility pattern. The corrected Expand action passed. Explorer tray restore and Quit, native ZIP saving and native startup JSON saving still require interactive verification.

One of two forced GUI harness teardowns recorded exit 70. The second shell was terminated by the harness after close-to-hidden, while disarmed. Supervisor stdin EOF at 14:43:37 UTC initiated shutdown. A blackout event and a zero-drop receipt flush were recorded. The supervisor then logged that the child failed to exit in time or stopped beating, killed it and recorded shutdown, killed=true, safe_off=Skipped and exit 70. The recorded longest gap of 116 ms covers normal monitoring, not the shutdown wait. Do not infer a three-second elapsed wait from the combined timeout message. Twelve fresh headless shell termination trials with staged clips all returned 0 in 24–43 ms. No test processes or temporary Windows tasks remained.

Keep this incident open. Compare ordinary tray Quit and forced teardown with timestamped shutdown steps and precise wait reasons. Preserve the watchdog, forced termination policy and exit classifications. No causal link has been established to the field report or to Apply.

## Extended playback

The final debug engine built from 8a740c17c409 passed 119 mixed cycles over 60 minutes in Chromium on Mickey. Each third cycle staged a 24-frame clip, checked advancement and alternated with two static cues. Diagnostics opened periodically. The last explicit blackout returned disarmed. Viewport checks covered 1366×768, 1920×1080 at 100% and 125%, 2560×1440 at 125% and 3840×2160 at 150% using Chromium scale emulation. This is separate from the Windows native checks and does not measure T52 memory or file descriptor growth.
