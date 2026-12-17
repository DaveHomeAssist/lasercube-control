# Safety audit: 2026-12-17 emission-path changes

Simulator and mock-USB only. The cube is PAUSED, so nothing here was run on hardware.

**Scope.** Every change made on 12-17 that touches what reaches the galvos or diodes.

**Questions per change.**
1. Does BLACKOUT still go dark at once?
2. Do keep-in and keep-out still bound every lit sample?
3. Does the dimmer still cap emission?
4. Can the change turn on output while DISARMED or PAUSED?

## Result

| Change | Commit | Blackout | Zones | Dimmer cap | Can light while DISARMED / PAUSED | State |
|---|---|---|---|---|---|---|
| Watchdog 1230 ms (T63) | `e0aeaf9` | ✅ hard `SET_OUTPUT(0)`, atomic disarm before any lock | n/a | n/a | No. It trips in ARMED as well as LASER ON (`is_armed`) | 🟢 |
| Soft blank `/api/blank` (T59) | `46b9d2d` | ✅ BLACKOUT is unchanged and still hard | ✅ filter blanks everything outside LASER ON | ✅ | No. It is only a LASER ON to ARMED transition, and is a no-op from DISARMED or ARMED (new test) | 🟢 |
| PAUSED 423 (T75) | `63a9343` | ✅ | n/a | n/a | **Gap found and fixed.** The check lived only in the HTTP handler, so `laser_on_by` itself would light a paused cube for any future non-HTTP caller. The guard is now inside `laser_on_by` too | 🟢 fixed |
| Keystone warp (T77/T80) | `32f0706` | ✅ | ✅ warp runs before keep-in and keep-out | ✅ geometry only | No | 🟢 |
| Adaptive corner dwell (T88) | `4cad4ca` | ✅ | ✅ frames still pass the full filter | ✅ | No | 🟢 |
| Nearest-neighbour path order (T81) | `4a25d5a` | ✅ | ✅ | ✅ | No | 🟢 |
| Auto-reconnect flag (T47 prep) | `7a6d47e` | ✅ | n/a | n/a | No. It disarms before connecting and reconnects DISARMED with a `0x81` read-back. The flag ships OFF | 🟢 |
| Framing level 12% (T64) | `a99bdd5` | ✅ | ✅ framing passes the same filter | ✅ `min(1, level/dimmer)` × dimmer is never above the dimmer, and is 0 at dimmer 0 | No. It needs LASER ON like any frame | 🟢 |
| Path timing shifts (T40, ANTIGRAVITY) | `ff8f3b8` | ✅ history cleared on reset and off-LaserOn | ✅ blocked samples (keep-in, keep-out, dwell) never relit | ✅ intensity is pre-baked into the channels, so emission stays ≤ dimmer | No | 🟢 |

## Tests added

| Test | What it proves |
|---|---|
| `safety::audit_feature_combos_keep_zones_dimmer_and_blackout` | 200 random cases with keystone, path timing, flips, scale, offset, a keep-out mask, a random dimmer, and corner-dwelled SVG or random frames. In every case: nothing is lit while DISARMED or ARMED; every lit sample is inside keep-in and outside keep-out; channel × intensity stays ≤ dimmer; and the first chunk after blackout is dark. More than 10k lit samples are checked |
| `usb_output::paused_cube_never_lights_through_any_laser_on_path` | With a mock cube connected and a PAUSED flag set, `laser_on_by` stays ARMED and no lit sample reaches the transport. Clearing the flag lets the same path light. It **fails without the fix** (checked by disabling the guard) |
| `usb_output::soft_blank_never_raises_the_output_state` | Soft blank from DISARMED or ARMED changes nothing. From LASER ON it only goes to ARMED |

Test isolation fix: under `cfg(test)`, `AppState` now points its PAUSED check at an empty temp dir. Before this, unit tests read the repo's own `STATUS.md`, which starts with PAUSED today. A test that needs PAUSED sets its own dir.

## Observations for Dave (no change made)

| # | Observation | Why it matters | State |
|---|---|---|---|
| 1 | PAUSED blocks new ARM and LASER ON but does not black out a cube that is already LASER ON when the flag appears | NICK-PC's PAUSE procedure already says "black out now". Engine auto-blackout on PAUSED would be a behaviour change | 🟠 Dave decides |
| 2 | A colour-balance min floor above 0 lets lit channels exceed the master dimmer | Already open as the brightness-ceiling decision. The audit test uses the default balance | 🟠 Dave decides |
| 3 | A negative `blanking_shift` pulled light from moving samples onto parked ones and stretched a static hold to 275 samples (11 ms) against the 250-sample (10 ms) limit | **Fixed** (spec violation): a second dwell pass now runs on the final lit stream after path timing. Test `blanking_shift_never_stretches_a_static_hold_past_the_dwell_limit` (shifts ±16/±32, chunks 97 and 1024) failed at 275 without the fix and passes with it | 🟢 fixed |

## Runs

| Suite | Result |
|---|---|
| `cargo test` | 191 unit + 17 integration passed (after the item 3 fix) |
| `cargo clippy --all-targets` | 0 warnings |
| `node scripts/ui_acceptance.js` | 97/97 |
