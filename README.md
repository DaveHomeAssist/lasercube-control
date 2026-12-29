# lasercube-control

Custom local control interface for Dave's **LaserCube 1.2W (Gen 1 USB)** (`LC207200086`, USB serial `431FD0D000000335`, `VID:PID 0x1fc9:0x04d8`).

## Video conversion simulator

[Open the standalone Clips / Video guide](tools/video_sim/README.md) for MP4 conversion, private playback, synthetic live input and the experimental Resolume receiver. The converter never attaches to an operator session. After Convert, **Export for Laser Live** writes a `.llvclip` that Laser Live can import from the Clips tab ([import spec](docs/specs/video-clip-import-v1.md)).

## Architecture
- **Backend:** Rust engine built on [`laser-dac`](https://github.com/ModulaserApp/laser-dac-rs) (MIT) with `lasercube-usb` (`rusb` + vendored `libusb 1.0.27` to avoid the macOS 26+/27 Homebrew `libusb 1.0.29` `IOUSBHostFamily` kernel panic).
- **Operator UI:** Local web interface served by the Rust engine with a live post-filter simulator preview, explicit arm/disarm controls, brightness cap, scan-zone masking, and watchdog status.
- **Safety first:** Treat the unit as a Class 4 laser at all times. Physical keys and external E-stop/killswitch remain the authoritative safety barrier. See [docs/OPERATOR.md](docs/OPERATOR.md) (v1.0 operator manual) and [docs/SAFETY-AND-WORKFLOW.md](docs/SAFETY-AND-WORKFLOW.md).

## Install

Prebuilt **unsigned** packages of **Laser Live**, the native app, are published on the [GitHub Releases](https://github.com/DaveHomeAssist/lasercube-control/releases) page on every `v*` tag, and as workflow artifacts from the `Native apps` workflow on every push. Laser Live opens the console in its own window with a tray / menu-bar icon; no browser is needed. Details: [docs/NATIVE-APPS.md](docs/NATIVE-APPS.md).

> **Laser Live starts disarmed in Simulator.** Choose **Source → Hardware USB** or **Source → Simulator** from the menu bar (macOS) or the window's menu bar (Windows). Save changes before switching. Each switch replaces the current session and starts disarmed. The app never remembers a hardware selection.

### macOS (Apple Silicon)

1. Download from a terminal (avoids browser quarantine) and verify the SHA-256 checksum:
   ```bash
   curl -LO https://github.com/DaveHomeAssist/lasercube-control/releases/latest/download/laser-live-macos-arm64.dmg
   curl -LO https://github.com/DaveHomeAssist/lasercube-control/releases/latest/download/SHA256SUMS.txt
   shasum -a 256 -c SHA256SUMS.txt --ignore-missing
   ```
2. Open `laser-live-macos-arm64.dmg` and drag **Laser Live.app** into **Applications**.
3. If you downloaded the `.dmg` in a web browser instead of `curl`, macOS adds a quarantine flag. Either clear it in Terminal:
   ```bash
   xattr -dr com.apple.quarantine "/Applications/Laser Live.app"
   ```
   or try opening the app once and then go to **System Settings > Privacy & Security > Open Anyway**.
4. Double-click **Laser Live.app**. The window's close button (Cmd+W) hides it and keeps the engine running; the menu-bar icon shows the output state. **Quit Laser Live** (Cmd+Q or the menu-bar icon) stops the engine.
5. To switch, disarm first and choose the mode in the native menu. Confirm to start a fresh session. Hardware USB attempts to connect with output off. Check the link and lock indicators separately. The menu does not arm or enable output. Use the existing operator checklist before any hardware session.
6. The Mac app reads the shared lock from the checkout at `~/Code/lasercube-control` or the configured `LASERCUBE_LOCK_DIR`. An attached window cannot replace another instance’s engine. Quit that instance and reopen Laser Live.

### Windows (x64)

Two downloads, same app: `laser-live-windows-x64-setup.exe` (per-user installer, no admin, Start Menu shortcut **Laser Live**) or `laser-live-windows-x64.zip` (portable). Laser Live needs the Microsoft Edge WebView2 Runtime, which Windows 10 and 11 normally already have; the installer checks for it.

1. Download the installer or the zip plus `SHA256SUMS.txt` from [GitHub Releases](https://github.com/DaveHomeAssist/lasercube-control/releases), then verify the checksum (`Get-FileHash .\laser-live-windows-x64-setup.exe -Algorithm SHA256`).
2. The files are unsigned, so SmartScreen may say "Windows protected your PC": click **More info > Run anyway**. For the zip, unblock it before extracting:
   ```powershell
   Unblock-File .\laser-live-windows-x64.zip
   ```
3. Start **Laser Live** from the Start Menu, or double-click **Laser Live.exe** (or **Launch Laser Live.cmd**) in the extracted folder. Closing the window hides it to the tray and keeps the engine running; **Quit Laser Live** in the tray menu stops the engine.
4. For real USB hardware, disarm, then choose **Source → Hardware USB** in the window's menu bar and confirm. It starts a fresh session with output off; it does not arm. **Source → Simulator** switches back. The app reads the hardware lock from the `PAUSE.json` beside `Laser Live.exe` (or `LASERCUBE_LOCK_DIR`), so keep that file in the folder: without it Hardware USB is refused. The package carries the repo's file as committed, and the installer keeps a file that is already there.
5. The engine command still works from PowerShell or Command Prompt in the install folder (`%LOCALAPPDATA%\Programs\Laser Live`) or the extracted zip:
   ```powershell
   .\lasercube-control.exe serve --allow-usb --port 8766
   ```

## Quick start

> **Prebuilt binaries:** Unsigned macOS arm64 and Windows x64 archives are published on the [GitHub Releases](https://github.com/DaveHomeAssist/lasercube-control/releases) page on every `v*` tag (and as workflow artifacts on every push to `main`).

> **Class 4 laser.** Everyone near the beam wears OD4+ eyewear for 445, 520 and 635 nm. The operator keeps a hand on the E-stop the whole time the keys are ON. Software blackout is a backup, never the only stop. Read [docs/SAFETY-AND-WORKFLOW.md](docs/SAFETY-AND-WORKFLOW.md) first.

### Simulator (no laser, any machine)

```bash
cargo build
cargo run -- serve --port 8799 --osc-port 9799
```

Open <http://127.0.0.1:8799>. The console boots **DISARMED** at 10% and the Live strip reads "Simulator only (USB output not enabled)". Press **1. ARM**, then **2. LASER ON**, pick a cue, then press **BLACKOUT** (or `Space` / `Esc`). Without `--allow-usb` nothing is ever sent to a cube. Use spare ports like these for testing; `8765` / `8766` / `9000` are the show ports.

**Clips:** the **Clips** tab holds your media. **Add** imports `.ild`, `.svg`, images, `.llvclip` files and folders, converts a movie, makes text, and animates an SVG. Select an item, press **Assign to pad**, then press a pad. Nothing in the tab arms the laser, and each clip passes the same output filter as the built-in patterns. Steps: [media library](docs/OPERATOR.md#media-library-clips-tab) and [SVG motion](docs/OPERATOR.md#svg-motion-drawings-that-move).

Checks (simulator only):

```bash
cargo test
cargo clippy --all-targets
node scripts/ui_acceptance.js
node scripts/walkthrough_window_check.js
python3 tools/osc-templates/osc_fire_check.py --port 8799 --osc-port 9799
```

The Node checks need Playwright; set `CHROMIUM_PATH` to use an installed Chrome. `osc_fire_check.py` needs the simulator above running.

### Real cube (Nick's PC, Windows)

Hardware arming order. Nothing fires without it:

1. **Connect** the DC power cable firmly at the cube, then USB. A loose DC cable resets the cube and drops USB.
2. **Start** the wall cam stream on `:8770`, aimed at the cube's status LEDs and the wall.
3. **Eyewear on**, reflective surfaces cleared from the beam area.
4. **Key ON.** After any power-up, cycle it: OFF, then ON.
5. **E-stop OUT** (red STOP released).
6. **Wait** for the E-stop box's white light to flash twice.
7. **Press GREEN once** on the E-stop box. Don't hold it or press it rapidly. If nothing changes after about 10 s, press it once more.
8. **camwatch** in terminal 1 (with the laser off, learn the dark baseline once first: `python camwatch.py --learn --url http://127.0.0.1:8770/stream --out out`):
   ```powershell
   cd tools\camwatch
   python camwatch.py --url http://127.0.0.1:8770/stream --out out
   ```
9. **Server** in terminal 2, from the repo folder (stays on `127.0.0.1`, no port-forward with `--allow-usb`):
   ```powershell
   target\debug\lasercube-control.exe serve --allow-usb --port 8766 --camwatch-log tools\camwatch\out\camwatch.jsonl
   ```
10. **Open** `http://127.0.0.1:8766` on that PC and connect USB. It starts DISARMED at 10%.
11. **ARM, then LASER ON.** Start with the Test Grid at 10 to 30%.
12. **Read** the Live strip and the CAM tile:
    - "Sending light, cam sees LIGHT" (CAM tile LIGHT): the cube is lasing.
    - "No light on camera: press the green RESET button once (after the white light flashes twice)": the cube is latched dark. Repeat steps 4 to 7.
    - With no camera, ARM asks you to confirm the E-stop check first.
13. **Blackout**: BLACKOUT button, `Space` or `Esc`. The laser goes off and the console stays ARMED: LASER ON relights it. **DISARM** (its own button, OSC `/lasercube/disarm`) also disarms, so ARM, then LASER ON, is needed again. The red E-stop is the hardware stop. The watchdog also disarms about 1.5 s after the page stops sending heartbeats.
14. **Finish**: DISARM, E-stop IN, key OFF, then Ctrl+C the server.

**Re-latches the cube** (dark until steps 4 to 7 again): DC power loss, or the interlock cycling (STOP pressed, E-stop cable or key off). USB unplug and replug, a software blackout (`SET_OUTPUT` 0 then 1), a server restart and an idle stream all re-light without GREEN (TASKS T6, Run 2, 2026-12-17). USB can't read the latch: trust the camera or your eyes, not the cube's output flag.

### Guided walkthroughs and show control

- Step-by-step checklists with a full-screen prompter: [tools/walkthrough/README.md](tools/walkthrough/README.md) (`walkthrough run <file> --prompter window`; dry runs are simulator-only).
- Stream Deck / Companion, QLab and Millumin: [tools/osc-templates/README.md](tools/osc-templates/README.md). OSC can select cues, set the dimmer, switch mode and black out. It can never arm.
- OSC status feedback and the session log: [docs/OSC-FEEDBACK-AND-SESSION-LOG.md](docs/OSC-FEEDBACK-AND-SESSION-LOG.md). Live monitor: [docs/LIVE_MONITOR.md](docs/LIVE_MONITOR.md).

## Versioning and history

Every change, decision and spec version is traceable in the repo, not only in chat.

- **Versions:** [Semantic Versioning](https://semver.org/). A release is a `vX.Y.Z` tag on `main`; a suffix (`-test.N`, `-rc.N`) makes it a pre-release. The `version` fields in `Cargo.toml` and `shell/Cargo.toml` carry the next tag's version (now `0.9.0-test.4`); the release workflow refuses a tag that does not match them, so bump both before tagging.
- **Changelog:** every push that changes behaviour, the UI, packaging or docs people rely on adds a line under `[Unreleased]` in [CHANGELOG.md](CHANGELOG.md) (Added, Changed, Fixed, Removed, Security), with the commit hash and task number. When a tag is cut, rename `[Unreleased]` to the version and date and start a new empty `[Unreleased]`.
- **Decisions:** every call Dave makes gets a dated row at the top of [docs/DECISIONS.md](docs/DECISIONS.md): what was decided, why, and where it is recorded (commit, doc or message). Open calls stay in [docs/DECISIONS-PENDING.md](docs/DECISIONS-PENDING.md) until decided.
- **Specs and plans:** a new version is a new file (`docs/specs/<name>-vN.md`) with a header (version, date, status, source) and a new row at the top of its change log; the old file is marked superseded and otherwise left alone. Never rewrite a spec in place under its old version. Index: [docs/specs/README.md](docs/specs/README.md).

## Verified Hardware Evidence
- [docs/verification/lasercube-usb-verification-12-17.md](docs/verification/lasercube-usb-verification-12-17.md) — 2026-12-17 read-only USB descriptor verification (`0x1fc9:0x04d8`, `WICKED` / `Laserdock.`, Interfaces 0 & 1 Alt 1 confirmed).
- [docs/verification/lasercube-descriptors.txt](docs/verification/lasercube-descriptors.txt) — Raw USB descriptors.
- [docs/verification/read-lasercube-descriptors.ps1](docs/verification/read-lasercube-descriptors.ps1) — Descriptor capture script.

## Current Stage
- Gates 1 and 2 passed. First light with our software on 2026-12-17 ([Gate 2B notes](docs/verification/gate2b-12-17/NOTES.md)); packaged Laser Live live test passed on 2026-12-18 ([illixir notes](docs/verification/illixir-12-18/NOTES.md)).
- Live state, the hardware lock and what is in progress: [STATUS.md](STATUS.md). Work queue: [TASKS.md](TASKS.md).
