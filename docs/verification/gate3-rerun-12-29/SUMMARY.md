# Gate 3 Simulator Acceptance Re-Run with Media and Motion (2026-12-29, T207)

Commit: `5233676` (`main`), plus the soak script changes that land with this folder. Most browser checks ran just before it, on `6d88b82`; only test files differ between the two.
Mode: Simulator only (no `--allow-usb`, no `--live --hardware`, no cube)
Machine: Linux cloud container, Chromium. macOS and Windows builds and tests run in CI.

## Results

| Area | Result | Evidence |
|---|---|---|
| `cargo build`, `cargo clippy --all-targets -- -D warnings` | PASS, 0 warnings | run by hand, no file |
| `cargo test --locked` | PASS (0 failed, 1 ignored probe) | `cargo-test.txt` |
| Hostile `.ild` files and hostile motion on the mock cube (T188, T206) | PASS (19/19) | `src/usb_output/tests/media_safety.rs` |
| Show, Burn, safety bar, OSC, viewport lock | PASS (204/204) | `ui_acceptance.txt` |
| Media library | PASS (55/55) | `media_acceptance.txt` |
| SVG motion editor | PASS (55/55) | `motion_acceptance.txt` |
| Video studio | PASS (49/49) | `video_acceptance.txt` |
| Text clips | PASS (37/37) | `text_acceptance.txt` |
| Picking and placing | PASS (156/156) | `pick_acceptance.txt` |
| Show file, timeline, reports, autosave | PASS (11, 43, 34, 10) | `show_file_check.txt`, `timeline_acceptance.txt`, `report_acceptance.txt`, `autosave_acceptance.txt` |
| Audit fixes | PASS (38, 63) | `audit_fixes_acceptance.txt`, `audit_rest_acceptance.txt` |
| Setup, panels, menu bar, keys | PASS (112, 113, 116, 61) | `setup_acceptance.txt`, `panels_acceptance.txt`, `menubar_acceptance.txt`, `keys_acceptance.txt` |
| Armed reminder and Rotate | PASS (51/51) | `armed_rotate_acceptance.txt` |
| Phone and watch remote | PASS (44/44) | `remote_acceptance.txt` |
| Operator manual steps | PASS (36/36) | `operator_docs_check.txt` |
| Walkthrough console window | PASS (15 checks) | `walkthrough_window_check.txt` |
| Walkthrough `validate` and `plan`, all 9 step files | PASS | `walkthrough-validate-plan.txt` |
| 30 minute soak with media pads cycling | PASS (436/436 media pads lit) | `soak-30m.txt` |

## Soak

Each cycle arms, turns the laser on, changes cue by click and by OSC, plays a
clip, fires one of four media pads (two drawings, a numbered sequence, a baked
motion) with the laser on and checks that this item is on air with light, then
disarms. Every third cycle imports an item into the library and deletes it.

| Measure | Result |
|---|---|
| Run time | 1,800 s, 436 show cycles, 7,154 heartbeats |
| Media pads on air with light | 436 of 436 |
| Library imports and deletes | 146 |
| Memory growth after warm up | 0.84 MB (17.1 to 17.9 MB), limit 20 MB |
| Open files growth | 0 (15 throughout), limit 8 |
| Watchdog trips while beating | 0 |
| HTTP errors | 0 |

An earlier 30 minute run the same day failed 1 of 436 media pad checks: output
read DISARMED once. `show_file_check.js` had been started at that moment and
used the same port as the soak (28775), so it was talking to the soak's server.
The soak now has its own port (28785). Both were run again, not at the same time.

## Notes

- `remote_acceptance.js` failed one check on the first run. The check sends a cue
  stamped with time 0 and expects it to be refused as late, which only holds
  once the engine is over 2 seconds old. The check now waits for that.
- Three of the new hostile clip tests failed on the macOS CI runner because they
  relied on machine speed. They pass here with every mock USB write 100 ms late.
- Nothing here was run on the cube.
