# Media library verification (2026-12-22)

T198, T199 and T201. Simulator and unit level only: no cube was connected or
armed, no `--allow-usb`, `PAUSE.json` untouched. Run in the cloud container
(Linux x86_64) on `main` at `fdf1291` plus this change.

| Check | Command | Result | File |
|---|---|---|---|
| Unit and integration tests | `cargo test --all-targets` | 581 passed, 0 failed | [cargo-test.txt](cargo-test.txt) |
| Lints (CI gate) | `cargo clippy --all-targets -- -D warnings` | 0 warnings | [clippy.txt](clippy.txt) |
| UI acceptance | `node scripts/ui_acceptance.js` | 188/188 | [ui_acceptance.txt](ui_acceptance.txt) |
| Show files, timeline, bug report | `node scripts/{show_file_check,timeline_acceptance,report_acceptance}.js` | 11/11, 53/53, 34/34 | |
| Soak, imports persisted | `SOAK_SECS=1800 node scripts/soak.js` | passed: 596 show cycles, 0 HTTP errors, 0 watchdog trips, memory +1.25 MB, open files unchanged | [soak.txt](soak.txt) |
| Licence notices (CI gate) | `python3 -I tools/licenses/check_notices.py --check` | OK, no new dependency | |

The S3 test (`assigning_media_changes_nothing_on_output_until_the_pad_fires`)
was checked by making `assign` fire the pad: it failed, and passes without that.
The 30 minute soak ran the `43ea4a7` build.

Not checked: real hardware, and the library folder on macOS and Windows beyond
what CI runs.
