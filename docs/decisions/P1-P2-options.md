# Open Decisions Memo: P1 (Runtime Brightness Ceiling) & P2 (Burn Speed Floor)

Date: 2026-12-17
Baseline: `main` (`60aecf0`)
Scope: Decision options only. No limits or code have been changed; Dave makes both calls.

---

## P1: Hard Runtime Brightness Ceiling While Laser Is On

> **Decided 2026-12-17 (T21):** Dave approved all brightness and power levels, so there is **no** runtime brightness ceiling. The master dimmer is a hard cap on every channel (D2 clamp, T193), and OSC still cannot arm. The options below are kept for the record.

### What the Code Does Today
- **`src/safety.rs:80-107`:** `SafetyConfig.brightness_cap` is the only master dimmer field (`0.0..=1.0`, defaults to `0.10`). There is no separate runtime ceiling above it.
- **`src/safety.rs:127-128` & `267-274`:** `SafetyConfig::sanitized()`, `set_config()`, and `set_dimmer()` clamp `brightness_cap` only to `0.0..=1.0`, whether the state is `Disarmed`, `Armed`, or `LaserOn`.
- **`src/safety.rs:376-384`:** `OutputFilter::apply()` scales every lit point directly by `cfg.brightness_cap`.
- **`src/osc.rs:38-42` & `src/server.rs:770-774`:** Incoming UDP OSC `/lasercube/dimmer` (float `0.0..=1.0` or int `0..=100`) calls `s.safety.set_dimmer(d)` directly. While `LASER ON`, a single OSC packet (e.g., Companion button or QLab fade to `1.0`) jumps live output straight to 100% (1.2 W Class 4).
- **`src/server.rs:1021-1026` & `src/ui/index.html:596-597,688`:** The UI Master Dimmer slider (`0..100`) and `POST /api/config` also accept up to `1.0` while live.
- *(Context: the walkthrough runner enforces a 50% cap on step files in `src/walkthrough/spec.rs`, but `lasercube-control serve` has no runtime ceiling.)*

### Options & Tradeoffs

#### Option 1A: Separate Hard Ceiling + Live Master Dimmer
Add a dedicated `max_brightness_ceiling` (set via CLI flag such as `--max-brightness` and/or editable in the UI **only while `DISARMED`**). `OutputFilter::apply()` enforces `effective = brightness_cap.min(max_brightness_ceiling)` (or maps OSC `0..1` proportionally into `0..ceiling`).
- **Pros:** Standard show-console model. Protects against both stray OSC packets and accidental UI slider clicks while still allowing smooth live fades up to the venue cap.
- **Cons:** Adds one extra config field and UI indicator; requires deciding whether OSC `1.0` clamps at the ceiling (honest power readout) or rescales to the ceiling (full fader throw).

#### Option 1B: Down-Only Brightness While `LASER ON`
Allow `set_dimmer()` and `POST /api/config` to **lower** `brightness_cap` at any time, but refuse any increase while `output_state == LaserOn` (must disarm to raise power).
- **Pros:** Minimal code change; guarantees neither OSC nor UI can ever spike power while live.
- **Cons:** Blocks legitimate live dimmer swells during shows and breaks live brightness ramps (such as Checklist B's `10% -> 15% -> 20% -> 25%` step-up without disarming).

#### Option 1C: OSC-Only Cap (UI Remains Uncapped)
Keep UI `POST /api/config` able to set `0.0..=1.0`, and clamp only `OscCommand::Dimmer` (either to a CLI `--osc-max-dimmer` limit or to the last UI-set `brightness_cap`).
- **Pros:** Directly solves the OSC-to-100% hazard with zero change to local UI ergonomics or live ramps.
- **Cons:** Does not guard against an accidental click on the local UI dimmer slider jumping to 100% while live.

### What Each Option Needs to Test
- **Unit (`src/safety.rs`):** `OutputFilter::apply()` never emits above the active ceiling; `set_dimmer()` and `set_config()` clamp or reject per the chosen rule; disarmed-only ceiling edits (1A) or down-only live edits (1B).
- **Server / OSC (`src/server.rs`):** OSC `/lasercube/dimmer 1.0` and `100` stay at or below the cap while `LaserOn`; session log records clamped/refused attempts; OSC status feedback (`/lasercube/status/dimmer`) reports the actual effective value.
- **UI (`scripts/ui_acceptance.js`):** Ceiling indicator stays engine-synced and cannot be raised while `LaserOn` (if 1A/1B).

---

## P2: Burn Speed Floor (`0.25` units/s Clamp vs. Honoring `0.15` Default)

### What the Code Does Today
- **`src/burn.rs:45` & `src/ui/index.html:563`:** `BurnConfig::default()` sets `speed_units_per_sec: 0.15`, and the UI defaults to `0.15`.
- **`src/burn.rs:56`:** `BurnConfig::sanitized()` allows `speed_units_per_sec.clamp(0.01, 2.0)`.
- **`src/svg_path.rs:165-167`:** `planned_step()` computes:
  `(speed_units_per_sec.clamp(0.01, 2.0) / pps.max(1000) as f32).max(1e-5)`
- **Why `0.15` runs at `0.25`:** At `25,000` pps, `0.15 / 25000 = 6e-6`, which hits the `1e-5` step floor. Actual speed becomes `1e-5 * 25000 = 0.25` units/s for every request at or below `0.25`.
- **`src/svg_path.rs:172-174`, `src/server.rs:515-517`, `src/safety.rs:324-330`:** `planned_speed()` returns `planned_step * pps` (`0.25`), which feeds the Burn stall guard. The planner and stall guard agree, but both silently disagree with the `0.15` default shown in the UI.
- **Point-count impact (`src/server.rs:526`):** `Src::BurnJob` clones the full `Vec<LaserPoint>` per pass (`scripts/ui_acceptance.js:230` already measures `385,030` points at `1e-5` step for the default SVG).

### Options & Tradeoffs

#### Option 2A: Keep the `1e-5` Step Floor (`0.25` units/s @ 25 kpps) and Align Default + UI
Raise `BurnConfig::default().speed_units_per_sec` and the UI slider floor/default to `0.25` (or display effective `planned_speed` alongside the slider when clamped at current PPS).
- **Pros:** Zero RAM or point-count growth, zero risk of lock/state lag, and the UI becomes honest. Slower effective heating can still be achieved via lower PPS or more passes.
- **Cons:** Cannot etch slower than `0.25` units/s at 25 kpps.

#### Option 2B: Lower the Step Floor (e.g., `1e-6`) to Honor `0.15` Directly
Reduce `.max(1e-5)` in `src/svg_path.rs:166` (for example to `1e-6`, reaching `0.025` units/s at 25 kpps) so `0.15` runs at true `0.15` (~1.67x longer per pass).
- **Pros:** Requested speed matches actual speed at 25 kpps without changing DAC PPS.
- **Cons:** Point count grows linearly as speed drops (`0.15` = 1.67x points; `0.05` = 5x points, ~1.9M points for a simple SVG). Cloning `Vec<LaserPoint>` in `src/server.rs:526` becomes heavier unless paired with a hard point-count cap or chunked streaming.

#### Option 2C: Auto-Scale Burn PPS Down at Low Speeds (Keep `1e-5` Step Floor)
Keep `step >= 1e-5` (bounding point count and RAM), and when `speed < 1e-5 * pps`, automatically lower the effective Burn PPS (down to `MIN_PPS = 1000`, which reaches `0.01` units/s at `1e-5` step) and restore Show PPS when the burn finishes or aborts.
- **Pros:** Honors exact `0.15` (down to `0.01`) units/s with zero extra points or memory growth.
- **Cons:** Requires calling `set_pps` on the DAC at burn start/stop (needs hardware verification on Firmware `3.7` at lower PPS) and updating the Burn stall guard and UI telemetry to track effective Burn PPS.

### What Each Option Needs to Test
- **Planner & Config (`src/svg_path.rs`, `src/burn.rs`):** `planned_speed()` matches requested speed (or documented clamp) across `0.05..2.0`; `BurnConfig::default()` and `sanitized()` stay consistent with the UI.
- **Stall Guard (`src/safety.rs`):** `burn_stall_guard_keeps_planned_motion_lit` and `burn_stall_guard_blanks_a_beam_slower_than_planned` pass at the lowest allowed speed (e.g., `0.15`).
- **Load & Watchdog (`scripts/ui_acceptance.js:220-248`):** Verify the 1.5 s heartbeat watchdog still disarms on time during a burn at the minimum allowed speed without memory/clone stalls (and for 2C, verify PPS restores cleanly on completion, abort, and blackout).

---

## P2 Decision (2026-12-18)

Dave chose a **0.02 units/s hard floor with a warning band** (project thread, decision card). It is option 2C with a lower floor.

- **Hard floor:** `BURN_SPEED_MIN = 0.02` units/s (about 1.2 mm/s at the estimated 60 mm per unit with the 25 cm burn lens; unmeasured). It is enforced in the engine (`BurnConfig::sanitized`, `svg_path::clamp_burn_speed` inside the planner), so the UI, the API, show files and any future remote control can't go below it. NaN or junk runs at the floor.
- **Warning band:** 0.02 to 0.05 units/s is allowed but flagged SLOW (smoulder and flare-up risk, stay with the job): `/api/state.burn_speed.slow`, an amber `· SLOW` on the speed label, and in the session log line.
- **Speed honoured, point count bounded:** the `1e-5` step floor stays. A running job and its cooldowns stream at `burn_pps = speed / 1e-5` (2 kpps at the floor, never above the Show rate). Framing stays at the Show rate, and the Show rate is put back when the job stops, is cancelled or blacks out. `0.15` now really runs at `0.15`.
- **Stall guards:** they already scale with the planned speed, and they now see the true speed. At the floor the single-anchor guard window is `1.5 x 0.015 / 0.02 = 1.125 s` and the hot-spot window is 3 s.
- **Why 0.02:** it covers the untested wood (1 to 3 mm/s) and veg-tan leather (2 to 6 mm/s) grids in `docs/research/gen1-burn-material-recipes.md`. It keeps a typo or a stray value from leaving the beam nearly still, and it keeps the stall window around 1 s, compared with 2.25 s at the old 0.01 config minimum.
- **Follow-ups:** T192 is the hardware check that firmware 3.7 takes the lower DAC rates mid-session. Once mm per unit is measured with the burn lens, restate the floor as about 1 mm/s.
