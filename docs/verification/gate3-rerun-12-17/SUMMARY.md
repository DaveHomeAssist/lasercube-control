# Gate 3 Simulator Acceptance Re-Run (2026-12-17)

Baseline commit: `eddaba4` (`main`, plus 1-line clippy fix in `src/svg_path.rs:265`)
Mode: Simulator only (no `--allow-usb`, no `--live --hardware`, Nick's PC untouched)
Ports used: `28765` (HTTP), `29000` (OSC), plus `28866`/`28868` for `walkthrough_window_check.js`

## Results Summary

| Area | Result | Evidence |
|---|---|---|
| `cargo build` | PASS (0 warnings) | `cargo-build.txt` |
| `cargo clippy --all-targets` | PASS (0 warnings) | `cargo-clippy.txt` |
| `cargo test` | PASS (92/92: 83 unit + 9 integration) | `cargo-test.txt` |
| Show Mode (9 cues `<= 500` pts + clip player cue 10) | PASS | `ui-acceptance.txt`, `show-osc-safety-check.txt` |
| Burn Mode (framing before Start, multi-pass + cooldown, stall guard) | PASS | `ui-acceptance.txt`, `cargo-test.txt` (`burn::tests::*`, `safety::tests::burn_stall_guard_*`) |
| Safety Bar (Space/Esc from every focus, 1.5 s watchdog under 385k-pt burn, zone clip) | PASS (watchdog disarmed in 1398 ms; 230 pts clipped) | `ui-acceptance.txt`, `show-osc-safety-check.txt` |
| OSC (`/cue/10`, `/dimmer`, `/mode`, `/blackout`, feedback) | PASS | `ui-acceptance.txt`, `show-osc-safety-check.txt`, `cargo-test.txt` |
| Viewport lock (`1440x900`, `375x812`, `2560x720`) | PASS (zero scroll) | `ui-acceptance.txt`, `show-*.png` |
| Walkthrough `validate` & `plan` (`checklist-a-step5-unplug.json`, `checklist-b-first-light.json`) | PASS | `walkthrough-validate-plan.txt` |
| Walkthrough console window (`--prompter window`) | PASS (14/14 browser checks) | `walkthrough-window-check.txt`, `window-*.png` |

## Artifacts in This Directory
- `cargo-build.txt`, `cargo-clippy.txt`, `cargo-test.txt`
- `ui-acceptance.txt` (26/26 passed)
- `show-osc-safety-check.txt` (6/6 passed)
- `walkthrough-validate-plan.txt`
- `walkthrough-window-check.txt` (14/14 passed)
- Screenshots: `show-1440x900.png`, `show-375x812.png`, `show-2560x720.png`, `window-1-preflight.png`, `window-2-armed.png`, `window-3-blackout.png`, `window-4-runner-lost.png`
