# Decision log

One row per decision, newest first: what was decided, why, and where it is
recorded. Only decisions with a source are listed. "Channel" means Dave's
Claude Duet project channel "laser" (message times in UTC); those messages are
not in this repo, so the row also names the commit or doc that carried the
decision out where one exists. Open calls live in
[DECISIONS-PENDING.md](DECISIONS-PENDING.md) until they are made; then they get
a row here.

How to add a decision: see [README.md, Versioning and history](../README.md#versioning-and-history).

| # | Date | Decision | Why | Recorded in |
|---|---|---|---|---|
| L21 | 2026-12-18 | The project keeps a proper history in the repo: [CHANGELOG.md](../CHANGELOG.md), this decision log, and every spec version as its own file under [docs/specs/](specs/README.md). | Dave: "I feel like we need proper history at this point." | Channel 20:47:57; this commit |
| L20 | 2026-12-18 | Every revision of a spec, doc or plan bumps the version in its title and adds a dated change-log row, newest first. Never rewrite in place under the old version. | The AV by Dave rewrite of the UI spec went into the same doc and kept the "v1" title. Dave: "please make sure versioning is happening, change logs, etc." | Channel 20:46:38; [Laser Live UI spec v2](specs/laser-live-ui-spec-v2.md) change log |
| L19 | 2026-12-18 | Laser Live UI follows the AV by Dave design system (Gaffer dark theme tokens from the avbydave repo) instead of its own palette; mode colours move to the suite's tokens (Live green, Forge blue, Blind violet). | Dave: "make it part of the AV by Dave ecosystem instead of inventing your own world." | Channel 11:18:51; [UI spec v2](specs/laser-live-ui-spec-v2.md). See note 1 below on the theme name in code |
| L18 | 2026-12-18 | Write a UI spec so the console reads like pro show-control software (grandMA3, ETC Eos, Pangolin Beyond); build nothing from it until Dave says so. | Dave asked for a spec after reviewing the screenshots ("how do we not make the interface look like..."). | Channel 11:17:12; [UI spec v1](specs/laser-live-ui-spec-v1.md) (superseded) |
| L17 | 2026-12-18 | Blind Apply writes only what Blind edited (pads, look, scan rate) and keeps a live cue or rate that moved during Blind. Apply never arms. | Copying the whole snapshot put back cue changes that arrived by OSC, DMX, MIDI, timecode or audio during Blind. | `53ed024`, merged as PR 3 (`9c9b4b9`) |
| L16 | 2026-12-18 | Release tags with a suffix (`v0.9.0-test.1`, `v1.0.0-rc.1`) publish as GitHub pre-releases. | Test builds must not look like a release. | `8b89c3a`; [.github/workflows/release.yml](../.github/workflows/release.yml) |
| L15 | 2026-12-18 | Native app downloads are named `laser-live-*`; the bundle id `com.davehomeassist.lasercube-control` and the `LaserCubeControl` log folder stay as they were; no separate Laser Forge launcher (Forge is reached from the console). | Product name is Laser Live; keeping the id and folders keeps existing setups working. | [NATIVE-APPS.md](NATIVE-APPS.md), `043ce0d` |
| L14 | 2026-12-18 | The native shell starts a DISARMED simulator only, never arms, never passes `--allow-usb`, never touches USB or `PAUSE.json`; its only POST is `/api/blackout`. Closing the window blacks out first; a shell crash or exit shuts the engine down; it never restarts the engine. | Safety lives in the engine; the window must not become a second way to light the cube. | [NATIVE-APPS.md](NATIVE-APPS.md), `eb63731`, `44f8012` |
| L13 | 2026-12-18 | Build the native Windows and macOS apps as a thin Rust tao + wry (+ tray) shell around `serve --supervised` over loopback HTTP. Land the plan from PR #1 on main and close PR #1; merge PR #2 (Helios fix) only if its tests pass. | Keeps the Rust engine the one source of truth. Dave: "Yes, do both" and "Build the App now!" | Channel 09:53:06, 09:55:19, 09:55:26; [docs/plans/native-shell-plan.md](plans/native-shell-plan.md) (`4c770cb`), `3885c32` |
| L12 | 2026-12-18 | Blind gets its own preview of the staged edit, plus a second view that shows what is live on the laser. | Blind is for editing, a visualizer is for seeing; Dave: "we should do both". | Channel 10:07:45; `f75c4e9`, `d01b88b` |
| L11 | 2026-12-18 | Add an Eos-style Blind key: edits are staged and nothing reaches the laser until Apply; Blind never arms and blocks Forge start, framing and resume. Each mode gets its own colour scheme so the screen shows which mode you are in. | Dave: "almost like the blind key at EOS" and "make the color scheme tell the story of what mode you're in." | Channel 09:59:21, 09:59:45; `f75c4e9`, `d01b88b` |
| L10 | 2026-12-18 | Product names: **Laser Live** for the app and show side, **Laser Forge** for the Burn / engraving side inside it, with a switch between them. | Dave rejected cube-based names ("It should be laser") and picked Laser Live; the Burn side gets its own name. | Channel 09:57:32, 09:58:33, 09:59:10; [NATIVE-APPS.md](NATIVE-APPS.md) |
| L9 | 2026-12-18 | `PAUSE.json` is the one hardware lock for every emit path; missing or unreadable counts as locked; a lock on `origin/main` locks too; managed only with `lasercube-control pause` (`set`, `clear`, `status`). The STATUS.md line and `PAUSED` file are retired (D5 as C). | Dave asked for the pause to be a deliberate, robust, universal hardware lockout. | T195, `bdb48d1`; [DECISIONS-PENDING.md](DECISIONS-PENDING.md) D1, D5 |
| L8 | 2026-12-18 | A lock that appears while ARMED or LASER ON runs one hard blackout; USB stays connected; ARM and LASER ON stay refused until `pause clear` (D1 option B). | A pause is meant to stop the cube, not only the next arm. | T143 `773bfbf`, T195 `bdb48d1`; [DECISIONS-PENDING.md](DECISIONS-PENDING.md) D1 |
| L7 | 2026-12-18 | USB auto-reconnect is ON: always comes back DISARMED, never sends `SET_OUTPUT(1)`, flap limit 3 reconnects in 10 minutes (D3 option B). | Dave's call; reconnect never re-lights. | T47, `a35cf3c`; [DECISIONS-PENDING.md](DECISIONS-PENDING.md) D3 |
| L6 | 2026-12-18 | Burn speed floor: 0.02 units/s hard floor, SLOW warning band from 0.02 to 0.05, Burn-only point rate so requested speeds are honoured (D4 / P2). | Dave's call (option 2C with a lower floor). | T22, `48d566d`; [decisions/P1-P2-options.md](decisions/P1-P2-options.md) |
| L5 | 2026-12-18 | The master dimmer is a hard cap on every channel: the colour-balance floor is clamped under it (D2 option B). | Dave's call; a balance minimum could lift output above the dimmer. | T193, `b75bf9a`; [DECISIONS-PENDING.md](DECISIONS-PENDING.md) D2 |
| L4 | 2026-12-17 | No runtime brightness ceiling; Dave approved all brightness and power levels (P1). OSC still cannot arm. | Dave's call. | T21; [decisions/P1-P2-options.md](decisions/P1-P2-options.md) |
| L3 | 2026-12-17 | Delivery: no PRs, push straight to `main` after `cargo test`, `cargo build` and `cargo clippy --all-targets` pass with zero warnings; never force-push `main`. Dave's standing rule says the same. | Keeps one line of history and nothing waiting on review. PRs #1 to #6 were opened by other tools anyway and were merged or closed onto main (see the changelog). | [AGENTS.md](../AGENTS.md) section 6 |
| L2 | 2026-12-17 | USB backend is `laser-dac` (MIT, `lasercube-usb` feature), not Wicked Lasers' `laserdocklib`; keep `rusb` with vendored `libusb 1.0.27` and never link Homebrew `libusb 1.0.29` on Apple Silicon. | `laserdocklib` is LGPL-3.0, archived, has infinite USB timeouts; Homebrew `libusb 1.0.29` has a known kernel panic on macOS 26+. | [AGENTS.md](../AGENTS.md) section 3 |
| L1 | 2026-12-17 | Build and verify v1 fully offline against the simulator before any live emission; `probe-info` stays strictly read-only on Interface 0. | The LaserCube 1.2W is a Class 4 laser that boots with `output_enabled = 1`. | [AGENTS.md](../AGENTS.md) sections 1, 5; `4d4aa39` |

## Notes

1. **Theme name in code vs spec.** The restyle that landed on main (`904bca1`,
   PR 4) says it uses the AV by Dave **Stage Slate** and Warm Paper tokens.
   UI spec v2 names the **Gaffer** dark theme and Call Sheet light theme from
   the avbydave repo. Nothing in the repo or the channel says whether these are
   the same tokens under two names or two different themes; settle it when the
   spec review lands.
2. **Hardware lock.** On 2026-12-18 09:48 UTC Dave said in the channel that the
   cube can be unpaused ("that whole pause thing was way overblown"). As of
   this commit `PAUSE.json` on main still reads `paused: true` (set by MICKEY
   2026-12-17 19:22 UTC); only `lasercube-control pause clear --by DAVE`
   clears it.
3. **Still open:** D6 (hatch job time against the 60 s job limit) and the
   items under Blocked in [STATUS.md](../STATUS.md).
