# STATUS.md

Read this file first before starting any task in `lasercube-control`.
When you finish a task, mark it `done` in `TASKS.md`, append one line to the Log below, and take the next `todo` task you own without waiting to be asked.

## Now
- **`main` hash:** `87f15a3` (`113` unit + `9` integration tests passing, `cargo clippy --all-targets -- -D warnings` clean).
- **What works:** First light **PASSED** on `2026-12-17` at `14:10 UTC` via our own server on Nick's PC (`DESKTOP-OAURU90`, port `:8766`, USB).
- **Active features on `main`:** Show Mode (9 cues + `.ild`/`.svg` clip player cue 10), Burn Mode (framing gate, multi-pass + cooldown, stall guard), LaserOS-style per-channel R/G/B `color_balance`, OSC receiver + Companion feedback, live monitor (`GET /api/live` + `--camwatch-log` camera verdicts), reusable walkthrough runner (`--prompter window`), `tools/camwatch`, and `tools/sweep/threshold_sweep.py`.

## Hardware Arming Order
Nothing fires without this exact sequence on the physical unit:
1. Both **keys ON**.
2. **E-stop OUT** (released).
3. Wait for the white light to flash twice, then press the **GREEN arm button on the E-stop box**. Nick presses it twice; the research notes cite the manual (p. 14) as one firm press after the white flashes, because rapid presses can fail. If it doesn't arm, press it again.

Physical keys, interlock, and E-stop always override software. Earlier dark runs on `2026-12-17` were caused by the GREEN arm button not being pressed.

## Who's On What
- **Nick's-PC Claude:** Hardware runs and brightness threshold sweep on `DESKTOP-OAURU90`.
- **Antigravity:** Features, tools, and docs in this repo (worktrees under `~/Code/_worktrees/lasercube-control/`).
- **Mickey Claude:** Review, rebase/land onto `main`, and cross-agent coordination.
- **laserbot:** Hardware, LaserOS, and protocol research.

## Open Questions
- **P1 (Dave's call):** Hard runtime brightness ceiling while the laser is on (so OSC cannot jump to 100%). See `docs/decisions/P1-P2-options.md`.
- **P2 (Dave's call):** Burn speed floor (`0.25` units/s clamp vs. honoring the `0.15` default). See `docs/decisions/P1-P2-options.md`.
- **P2:** Unknown local process probing port `:8766` on Nick's PC without a `Host` header (currently blocked by `check_request()`).
- **Ops (Dave's call):** SSH over Tailscale to Nick's PC (`DESKTOP-OAURU90`).

## Log (append-only)
One line per landed change on `main` (`hash | YYYY-MM-DD | one sentence`):

- `65f99b6` | 2026-12-17 | Fixed USB black-samples bug by sending `blank_frame()` instead of an empty `Frame`.
- `0bf465e` | 2026-12-17 | Added Nick's PC Checklist B operator scripts with styled no-flash pop-ups.
- `e0308ee` | 2026-12-17 | Added solo first-light walkthrough edition with `find_light` and webcam frames.
- `e8c837e` | 2026-12-17 | Added USB LISTEN diagnostic logging and two no-light regression tests.
- `d73d6ad` | 2026-12-17 | Cleaned up clippy `is_none_or` lint in USB LISTEN diagnostic.
- `816f75c` | 2026-12-17 | Added no-laser webcam check module (`camera_check` / `camera_preview`) to walkthrough runner.
- `feba10f` | 2026-12-17 | Added Live Monitor telemetry, verdict logic, `GET /api/live`, and UI live strip.
- `30a006c` | 2026-12-17 | Added `tools/nick-pc/nick-gate.ps1` snooze pop-up gate for hands-on steps.
- `62f9a39` | 2026-12-17 | Fixed dimmer stall so the output filter applies dimmer live without waiting on the config lock.
- `772e757` | 2026-12-17 | Added `tools/camwatch` read-only webcam beam and light detector with test fixtures.
- `9b2e72d` | 2026-12-17 | Recorded Gate 2B hardware state through `772e757`, `10%` no-light run, and threshold hypothesis.
- `1d153e0` | 2026-12-17 | Added `tools/sweep/threshold_sweep.py` stdlib HTTP brightness sweep script and README.
- `8d9c86a` | 2026-12-17 | Added LaserOS-style per-channel R/G/B `color_balance` (`min`, `max`, `gamma`) to safety filter, API, and UI.
- `ff53a41` | 2026-12-17 | Recorded Gate 2B first light PASS at `14:10 UTC` and confirmed green arm button root cause.
- `c261bff` | 2026-12-17 | Noted `color_balance` first cut landed on `main` at `8d9c86a`.
- `02570bc` | 2026-12-17 | Added the GREEN arm button re-arm step to every pre-fire checklist and pop-up on Nick's PC.
- `87f15a3` | 2026-12-17 | Added `--camwatch-log` tail reader, combined live/cam verdicts, UI Cam cell, and Windows run docs.
- `dd0382a`+ | 2026-12-17 | Added `EmissionSensor` camera trait, `latched` E-stop verdict in `/api/live` (3 s of lit data with a dark cam), amber UI banner, manual E-stop check at ARM without a camera, and "GREEN once after the white light flashes twice" wording in scripts and docs.
- `642d4f7` | 2026-12-17 | Added `docs/research/dark-output-and-estop-latch.md` (ruled-out causes, US latch triggers, other USB software) and fixed ROADMAP Gate 2B GREEN wording.
