---
title: In-app updates for Laser Live
version: 1
date: 2026-12-22
status: proposed, nothing built
source: written in the repo (Dave, project chat 2026-12-22, "spec it")
---

# In-app updates for Laser Live v1

Laser Live tells the operator when a newer version is out, gets it in the
background, and shows **Update and restart** when it is ready. It never
downloads, installs or restarts while the laser is armed, lit or in a show.

Builds on [the T185 research](../research/v1-packaged-app-updates.md) and
replaces the scope of T189 once Dave approves it. Until then T189 stands.

## 1. What changes from today

| Topic | Today | This spec |
|---|---|---|
| Finding out | Someone sends a link | The app checks a signed feed and shows it in the status bar |
| Getting it | Browser download | The app downloads and checks it (phase 2) |
| Installing | Run the installer, or unzip by hand | One click, one confirmation, restart (phase 2) |
| Going back | Find an old release | **Go back to the previous version** in the menu (phase 2) |
| T189: badge off by default | Planned | On by default in the packaged app, with a menu switch (U2) |
| T189: no self-updater in v1.0 | Planned | Still true for phase 1. Phases 2 and 3 add it and do not hold up v1.0 (U4) |
| T185 rule: never update from the web UI | Research rule | The page may show the button and ask. The native shell decides, confirms and does the work |

Two facts on 2026-12-22 shape the design:

- Every published release is a pre-release, so GitHub's "latest release"
  address returns 404. The app needs its own feed.
- No build already out there has an updater. Everyone needs **one more manual
  install** to get the first build that has it.

## 2. What the operator sees

One item in the existing bottom status bar. No layout shift, no page scroll,
no pop-up that appears by itself.

```
| Engine running | Output Disarmed | ... | 0.9.1 is ready  [Update and restart] [Later] | Blackout Space or Esc |
```

| State | Status bar text | Buttons | Phase |
|---|---|---|---|
| Up to date, offline, or check failed | nothing | none | 1 |
| Newer version out | `Laser Live 0.9.1 is out` | **Download** (opens the release page), **Later** | 1 |
| Downloading | `Getting 0.9.1, 42%` | **Cancel** | 2 |
| Ready | `0.9.1 is ready` | **Update and restart**, **Later** | 2 |
| Ready but held | `0.9.1 is ready. Waiting: timeline is playing` | none | 2 |
| This copy cannot update itself | `Laser Live 0.9.1 is out` | **Download**, **Later** | 2 |
| Just updated | `Updated to 0.9.1` until dismissed | **What's new** (opens the release page), **Dismiss** | 2 |
| Update failed | `Update to 0.9.1 did not install. Still on 0.9.0.` | **Details**, **Try again** | 2 |

- **Later** hides that version until the next launch.
- The whole item is hidden while the output is ARMED or LASER ON. During any
  other hold in section 3 it has no buttons, and shows only the quiet waiting
  text if an update is ready.
- Space and Esc stay Blackout, even with an update button focused. Update
  buttons answer to a click or Enter only.
- **Update and restart** opens a native confirmation: "Install Laser Live
  0.9.1 and restart? The current session closes. Save your show first. Laser
  Live reopens in Simulator, disarmed."

Menus: Windows gets a **Help** menu beside Mode; macOS uses the Laser Live menu.

| Menu item | Does |
|---|---|
| Check for Updates | Checks now and always answers, including "You are up to date" and "Could not check" |
| Check automatically | On or off, remembered per user |
| Go back to 0.9.0 | Shown only when a previous version is kept (section 6) |

## 3. When updates must wait

The engine owns this answer, because only it knows the whole state.
`GET /api/state` gains `update_hold`, a list of reasons. An empty list means
clear. A missing field, no answer or an unknown value counts as held.

| Hold | Condition |
|---|---|
| Output live | Output state is anything but DISARMED |
| Recently live | Any arm in this session within the last 10 minutes. This covers a Disarm between songs |
| Timeline in use | Timeline is playing, paused or holding for GO. Stop clears it |
| Timecode running | Incoming timecode is moving |
| Burn in use | Burn is framing, running, cooling down or paused |
| Blind edits | Blind holds staged edits |
| Walkthrough | The walkthrough runner sent a heartbeat in the last 5 s (it starts naming itself in that request) |

The same rules apply in Simulator and Hardware USB, so rehearsal behaves like
the show. "Recently live" ends early if the operator quits and reopens the
app, because a new session has not been armed.

| Step | Allowed when |
|---|---|
| Automatic check | No holds, Simulator session, 30 s after start and then every 6 hours |
| Automatic download | No holds, Simulator session. A hold that appears mid-download cancels it and deletes the partial file |
| Manual check | No holds, either mode |
| Install and restart | No holds, the operator clicked **and** confirmed. Never on a timer, never at quit |

Holds are read again after the confirmation closes. Any hold cancels the
install and leaves everything as it was.

## 4. The feed and its signature

### 4.1 Where

A branch named `updates` in this repo holds one file per channel,
`v1/test.json` and `v1/stable.json`, read over HTTPS from
`raw.githubusercontent.com` (cached about 5 minutes). Moving the feed later
needs a build that knows the new address.

- A build with a suffix (`0.9.1-test.1`) reads `test`. A build without one
  reads `stable`. A stable release is written to both, so testers move onto it.
- Versions compare by the Semantic Versioning rules, so `test.10` is newer than
  `test.9`, and `1.0.0` is newer than `1.0.0-rc.1`.

### 4.2 What it holds

```json
{ "format": "laser-live-update", "v": 1, "payload": "<exact JSON text>", "sig": "<minisign signature of payload>" }
```

The payload:

| Field | Meaning |
|---|---|
| `channel`, `seq` | Channel name, and a number that only goes up |
| `version`, `commit`, `published_at` | The release. The tag is always `v` + version |
| `min_from` | Oldest version that may update in the app. Older ones get **Download** |
| `assets` | For each of the three package types: exact size and SHA-256 |

One file carries both parts, so the app cannot pair a new payload with an old
signature. The payload holds no web address: the app builds every address from
the fixed repo path and the version it parsed.

### 4.3 What the app checks, in order

1. The signature matches one of the public keys built into the app. Nothing in
   the payload is read before this passes.
2. Format, channel and version parse. Unknown `v` means "use Download".
3. `seq` is not lower than the highest one seen, and the version is newer than
   the running one. The app never moves to an older version from the feed.
4. The download matches its size and SHA-256. This is checked again just before
   the install.

Any failure deletes the file, changes nothing and logs why. Withdrawing a bad
release means signing a new payload with a higher `seq` and the last good
version: apps stop offering the bad one and delete a downloaded copy.

### 4.4 The signing key

**Recommended (U1): Dave holds it, on Mickey, and signs each release himself.
GitHub never has it.** Agents and workflows can push to this repo. If the key
were a GitHub secret, anyone or anything with push access could send code to
every installed copy of an app that drives a Class 4 laser.

Two public keys go into the app: the everyday key, and a spare whose private
half is stored offline. If the everyday key is lost or leaked, the spare signs
a release that replaces it, and nobody has to reinstall by hand.

This signature proves the update came from Dave. It does not remove the
Windows or macOS "unknown developer" warnings; those need paid signing (T86).

### 4.5 Releasing

Publishing a release and offering it to installed apps are two separate steps.

| Step | Who | What |
|---|---|---|
| 1 | Release workflow | Builds, tests and publishes as today. It also stops if the packaged `PAUSE.json` does not read `paused: false` |
| 2 | Dave, on Mickey | Runs `scripts/sign-release.sh v0.9.1` |
| 3 | Script | Checks the tag is on `main` and its run was green, downloads the packages, checks them against `SHA256SUMS.txt`, and shows version, commit and sizes |
| 4 | Dave | Types the version to confirm. The script signs the payload and `SHA256SUMS.txt` |
| 5 | Script | Uploads `SHA256SUMS.txt.minisig`, pushes the feed file to `updates`, then reads the public feed back and verifies it |

Until step 5, no installed app knows the release exists.

## 5. Installing

### 5.1 How each copy updates

| Copy | How the app recognises it | How it updates |
|---|---|---|
| Windows installer | `unins000.exe` beside the app, and the installer's registry entry names this folder | Runs the new `-setup.exe` silently into the same folder |
| Windows portable ZIP | No `unins000.exe`, folder is writable | Replaces only the files listed in the package, one by one, in the same folder |
| macOS app (DMG) | Running from an `.app` in a writable folder | Builds the complete new app beside the old one, then swaps the two. Phase 3 |
| Anything else | macOS terminal archive, read-only folder, run from inside the DMG or a ZIP preview, a copied installer folder | **Download** only |

Installer options: `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART
/NOCLOSEAPPLICATIONS /DIR=<this folder> /LOG=<file>`. The no-close option
matters: the installer must never close a running engine by itself.

Packages gain `package-files.json`, the list of files they contain. The portable
update uses the old and new lists, so it can retire files that are gone and
leaves everything it does not know alone, including `verification\` evidence.
A shipped file the user edited, such as a walkthrough step file, is replaced;
the edited copy is kept in the previous version.

### 5.2 Sequence

| # | Step | If it fails |
|---|---|---|
| 1 | Operator clicks and confirms; the shell reads the holds again | Cancel, app keeps running |
| 2 | Refuse if this window is attached to an engine it did not start, or another `lasercube-control` is running on the computer | Say which, app keeps running |
| 3 | Check free space (three times the package), then the package's size and SHA-256 again | Cancel, app keeps running |
| 4 | Copy the current app to the updates folder as the helper, and write the plan file | Cancel, app keeps running |
| 5 | `/api/disarm`, confirm DISARMED, close the engine the normal way, and wait for exit code 0 and a closed port | **Stop.** Nothing installed. Show the existing exit 70 or PRESS E-STOP message |
| 6 | Start the helper, close the window | Reopen the old version |
| 7 | Helper waits for the app to be gone, then saves the current version as "previous", without `PAUSE.json` | Reopen the old version |
| 8 | Helper installs, as in 5.1 | Put the previous version back |
| 9 | Helper runs the new app's existing `--self-test` on spare ports (Simulator only) | Put the previous version back |
| 10 | Helper opens the new version, which starts in Simulator, DISARMED, as always | Put the previous version back, say so |

- Nothing in this sequence kills an engine. If one will not close, the update
  does not happen.
- The helper clears `LASERCUBE_ENGINE` before the self-test, so it tests the
  engine it just installed.
- Windows sometimes ends a clean session with exit 70 (T227). Step 5 would then
  stop every update on that PC. So after a stop with exit 70, the next launch
  asks "Install 0.9.1 now?" **before** it starts an engine, and continues from
  step 6. After exit 99 it does not ask; the E-stop warning comes first.
- Power loss: the helper records each move in the plan file. The app checks for
  an unfinished plan before it starts an engine, and finishes or undoes it
  first. `Laser Live.exe` is replaced last in a portable folder, so there is a
  working app to do that. If the installer is cut off and leaves no app, the
  user reinstalls by hand.

### 5.3 `PAUSE.json`: updates never lock the hardware

Dave's standing rule (2026-12-22): do not lock again unless he says so. A
missing or unreadable file counts as locked, so this file gets its own rules.

| # | Rule |
|---|---|
| P1 | If `PAUSE.json` exists, the updater never opens it for writing, moves it, replaces it or deletes it. Install, failure, undo and going back all leave it byte for byte the same, whatever it says |
| P2 | If it is missing, the update adds the packaged one, as the installer does today |
| P3 | A release whose packaged `PAUSE.json` is not `paused: false` does not publish. Only Dave can decide otherwise |
| P4 | Every new build must read `PAUSE.json` files written by older builds. A test keeps a sample of every form the file has had |
| P5 | The updater never touches `LASERCUBE_LOCK_DIR` or the checkout that macOS uses for its lock |

### 5.4 What else survives

Media, bug reports, logs, settings and show files live outside the app folder
and are not touched.

## 6. Going back

**Go back to 0.9.0** runs section 5.2 with the kept previous version, under the
same holds. It works offline, which matters at a gig. One previous version is
kept, and only after the first in-app update.

The confirmation warns: "Shows saved in 0.9.1 may not open in 0.9.0, or may
lose pad clips if you save them again." Older builds refuse unknown top-level
show fields and silently drop unknown pad fields. The updater cannot back up
shows, because they are saved wherever the operator chose.

## 7. How it is built

| Piece | Where | Notes |
|---|---|---|
| `update_hold` | Engine, `src/server.rs` | The engine's only change. It never uses the network for updates |
| Check, download, verify, plan | Shell, new `shell/src/update.rs` | Decisions are pure functions in `policy.rs`, tested on every OS |
| Helper | Shell, `--apply-update <plan>` | Same program, run from a copy |
| Status bar item | `src/ui` | Set by the shell. Text is set as text, never as HTML |
| Page to shell | Existing message channel | Four exact messages: open, install, later, cancel. Main window only. Everything else is ignored |

- **Network:** the shell runs the `curl` that ships with Windows and macOS, by
  full path, HTTPS only, with size and time limits. No web library is added,
  and the signature check means the network is never trusted.
- **Unpacking:** Windows `tar.exe`, macOS `hdiutil` and `ditto`, only after the
  checks in 4.3.
- **One new library (U3):** `minisign-verify` 0.3.2 (MIT, no dependencies of its
  own). Dave asked to approve third-party code first (L32). Checking signatures
  with hand-written code is not a safe alternative.
- **Privacy:** a check is an ordinary request to GitHub. It sends no ID, serial
  number, show data or usage.
- **Files:** settings, downloads, plan and previous version go in an `updates`
  folder beside the existing Laser Live logs on Windows, and in the app's
  Application Support folder on macOS. The new files for a swap are unpacked
  on the same drive as the app.
- **Decision L14 holds:** the shell still starts Simulator only and never arms.
  An update does not return to Hardware USB; the operator picks it again.

## 8. Phases

| Phase | Delivers | Starts when | Done when |
|---|---|---|---|
| 1 | Signed feed, signing script, `PAUSE.json` release check, badge with **Download**, menu items | Dave approves. Work can start with a test key; release needs U1 and U3 | Tests 1 to 7 pass, and a real signed feed is read by a packaged build on Windows and macOS |
| 2 | Background download, **Update and restart** and going back, for both Windows copies | Phase 1 shipped; spike W passes | Tests 8 to 19 pass on Windows, plus one real update of each copy on a real PC |
| 3 | The same on macOS | Phase 2 shipped; spike M passes | Tests 8 to 19 pass on macOS, plus one real update on Mickey |

| Spike | Question | If the answer is bad |
|---|---|---|
| W | Does an unsigned update downloaded by `curl` start without a SmartScreen prompt, and what does Smart App Control do to it? | Windows keeps **Download** until builds are signed |
| M | Does macOS let an ad-hoc signed app replace itself in Applications without an App Management prompt or block? | macOS keeps **Download** until there is a Developer ID |

Expected on macOS: microphone permission is asked again after each update,
because ad-hoc builds have no stable identity. A Developer ID fixes that too.

## 9. Tests

All run in the simulator. None needs a cube.

| # | Test |
|---|---|
| 1 | With **Check automatically** off, no network process starts |
| 2 | Bad signature, wrong key, changed payload, wrong channel, lower `seq`, older or equal version: no badge, nothing saved except the log |
| 3 | The spare key is accepted |
| 4 | Version order, including `test.9` to `test.10`, `rc` to final, and malformed input |
| 5 | A release package with `paused: true`, or with no `PAUSE.json`, fails the release workflow |
| 6 | Space and Esc black out with an update button focused; the page does not scroll at any supported size |
| 7 | The page cannot make the shell open any address except this repo's release page |
| 8 | Each hold in section 3, alone, blocks download and install. A missing `update_hold` blocks both |
| 9 | Arming during a download cancels it and removes the partial file |
| 10 | Arming between the click and the confirmation cancels the install |
| 11 | Installer copy: old version to new, relaunch, DISARMED Simulator |
| 12 | Portable copy: the same, with unknown files and `verification\` untouched |
| 13 | `PAUSE.json` in four forms (`false`, `true`, damaged, missing) through update, forced failure and going back: the first three stay byte for byte the same, and the missing one gets the packaged file |
| 14 | Changed package on disk after download: refused before the engine is closed |
| 15 | Engine exit 70 and 99 at step 5: nothing installed, right message, right behaviour on next launch |
| 16 | New version fails its self-test: the previous version is back and runs |
| 17 | Helper killed at each move: next launch finishes or undoes it, and never runs a mixed shell and engine |
| 18 | Attached window, second engine, read-only folder and low disk space: refused with a plain reason |
| 19 | Going back works with the network off |

## 10. Decisions for Dave

| # | Decision | Options | Recommended |
|---|---|---|---|
| U1 | Who holds the signing key | A: Dave, on Mickey, signs each release. B: a GitHub secret, signs by itself. C: nobody; no in-app installs | **A.** The cost is one command per release |
| U2 | Automatic check | A: on, with a menu switch. B: off until turned on (T189 today) | **A.** An update notice that is off is one nobody sees |
| U3 | Add `minisign-verify` | A: yes. B: no, which leaves only a badge that proves nothing | **A** |
| U4 | v1.0 | A: phase 1 in v1.0, phases 2 and 3 when ready. B: hold v1.0 for all three | **A.** Hardware gates should decide v1.0 |

## 11. Out of scope

- Updates installed without a click, at quit, or on a schedule
- Partial (delta) downloads
- Updating copies run from a source checkout, such as Nick's desktop
- Updating any other machine from this one
- Paid Windows or macOS signing (T86)
- Any change to arming, blackout, the watchdogs or the hardware lock

## 12. Evidence

| Claim | Status | Source |
|---|---|---|
| Installer keeps an existing `PAUSE.json`, adds a missing one, does not relaunch when silent | Confirmed | `packaging/windows/lasercube-control.iss` |
| Missing, damaged or unknown-field `PAUSE.json` counts as locked | Confirmed | `src/pause.rs` |
| Windows reads the lock beside the app; macOS reads it from the checkout | Confirmed | `shell/src/gui/mode.rs` |
| "Latest release" returns 404 today | Confirmed 2026-12-22 | GitHub API; both published releases are pre-releases |
| `raw.githubusercontent.com` caches for 5 minutes | Confirmed 2026-12-22 | Response header `max-age=300` |
| `minisign-verify` 0.3.2, MIT, no dependencies | Confirmed 2026-12-22 | crates.io |
| Inno Setup silent options behave as used here | Confirmed from docs, not yet run | [Inno Setup command line](https://documentation.help/Inno-Setup/topic_setupcmdline.htm) |
| Smart App Control can block unsigned apps it does not know | Confirmed from docs | [Smart App Control](https://textslashplain.com/2026/04/28/smart-app-control/) |
| Building a full new app and moving it into place is Apple's advice | Confirmed from Apple staff; ad-hoc apps not covered, hence spike M | [Apple forum 779326](https://developer.apple.com/forums/thread/779326) |
| Ad-hoc apps look like a new app after each update | Confirmed from Apple staff | [Apple forum 795739](https://developer.apple.com/forums/thread/795739) |
| `curl` and `tar` are present on every supported Windows PC | Likely; check in spike W | None yet |
| Files fetched by `curl` avoid the SmartScreen prompt | Likely; check in spike W | None yet |

## Change log

| Version | Date | Change |
|---|---|---|
| v1 | 2026-12-22 | First version. Signed feed, badge, Windows and macOS update and restart, going back, `PAUSE.json` rules. |
