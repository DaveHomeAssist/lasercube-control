# Laser Live: the native Windows and macOS app

Laser Live is a thin native window around the same engine and web console you
get from `lasercube-control serve`. It follows
[plans/native-shell-plan.md](plans/native-shell-plan.md): a small Rust shell
(`shell/`, tao + wry + tray-icon) starts `lasercube-control serve --supervised`
on loopback, waits until the engine reports a DISARMED simulator, and then
shows `http://127.0.0.1:8765/` in its own window. Nothing about the engine,
the console, or its safety rules changes.

Product name: **Laser Live**. The bundle id (`com.davehomeassist.lasercube-control`),
crate names, binary names (`lasercube-control`, `lasercube-shell`), ports and
log folder (`LaserCubeControl`) are unchanged so existing setups keep working.

## What ships

| Platform | Artifact | Contents |
|---|---|---|
| macOS arm64 | `laser-live-macos-arm64.dmg` | `Laser Live.app` (`Contents/MacOS/lasercube-shell` + `lasercube-control`) |
| macOS arm64 | `laser-live-macos-arm64.tar.gz` | both binaries for terminal use |
| Windows x64 | `laser-live-windows-x64-setup.exe` | per-user Inno Setup installer to `%LOCALAPPDATA%\Programs\Laser Live`, Start Menu shortcut |
| Windows x64 | `laser-live-windows-x64.zip` | portable: `Laser Live.exe`, `lasercube-control.exe`, `Launch Laser Live.cmd`, `PAUSE.json` |

All builds are unsigned (macOS ad-hoc signed). See [Signing](#signing-and-notarization).

## How it behaves

| You do | Laser Live does |
|---|---|
| Open the app | Starts the supervised engine in simulator mode, DISARMED, never `--allow-usb`. Shows a loading page until `/api/state` reports a DISARMED simulator. |
| **Source → Hardware USB** or **Source → Simulator** (macOS menu bar, Windows window menu) | Save before changing modes. Confirming replaces an owned, disarmed session. The shell confirms disarm, waits for a clean supervisor exit and starts a fresh supervised engine. USB uses a separate loopback port. The lock folder is `LASERCUBE_LOCK_DIR`, else the checkout at `~/Code/lasercube-control` on macOS and the folder holding `Laser Live.exe` on Windows (the package ships the repo's `PAUSE.json` as committed; the installer never overwrites one already there). The engine attempts USB connection with output off. The console opens only on a matching DISARMED response. |
| Close the window (X, Alt+F4, Cmd+W) | Hides it; the engine keeps running. If the output was not known to be DISARMED, it sends `POST /api/disarm` first (since T235 `/api/blackout` stays ARMED) and hides only once DISARMED is confirmed; otherwise the window stays and a warning explains why. |
| **Export** in the Video studio | Opens the system save window for the file the console hands over, then writes it beside its final place and moves it over (`shell/src/save.rs`, T287). Only the main window can ask. The engine is not told, and the output does not change. |
| Minimize while armed | Sends DISARM within one 250 ms poll. |
| Tray / menu-bar icon | Shows DISARMED (grey), ARMED (yellow), LASER ON (red) or NO ANSWER (purple). Menu: Show, Hide, **DISARM (laser off)**, Quit. |
| Quit (tray, Cmd+Q) | Closes the supervisor's stdin and waits up to 15 s for a clean exit. Never kills it. |
| Shell crashes or is force-killed | The OS closes the pipe; the supervisor sees stdin EOF and shuts down (USB mode would run `safe_off`). No orphan engine. |
| Engine exits on its own | Laser Live shows why and closes. Exit 70 = fault, 99 = **PRESS E-STOP**. No automatic restart. |
| Windows logoff / shutdown | Registers "Turning laser output off" as the shutdown block reason and gives the supervisor the short (5 s) stop. |
| macOS logout / Dock Quit | Same short stop through `applicationWillTerminate`. |
| Port 8765 already answered | Attaches to that engine instead of starting a second one, and does not stop it on Quit. |

If the last session ended with a fault or PRESS E-STOP (for example during a
logoff with no one to see it), the next launch shows that first.

### Safety rules kept

- The shell never arms, never sends `/api/heartbeat`, never opens USB itself,
  never writes PAUSE.json and never calls `/api/unlock`. Its only POST is `/api/disarm` (it was `/api/blackout` until T235); a unit test
  scans the shell source for any other engine route.
- Arm/disarm, the 1230 ms UI heartbeat watchdog, PAUSED, Host/Origin checks
  and PAUSE.json all stay in the engine and the console, unchanged.
- The webview may only navigate inside `http://127.0.0.1:{port}`; new windows
  are refused; devtools are off in release builds.
- The engine stays a console binary; only the shell uses the Windows GUI
  subsystem. No kill-on-close Job Object.

### Logs

- macOS: `~/Library/Logs/LaserCubeControl/server.log` and `last-exit.json`
- Windows: `%LOCALAPPDATA%\LaserCubeControl\logs\` (WebView2 data in `%LOCALAPPDATA%\LaserCubeControl\WebView2`)

## Build it yourself

```bash
cargo build --release                                   # engine
cargo build --release --manifest-path shell/Cargo.toml  # shell
cargo test --manifest-path shell/Cargo.toml
# Headless checks (any OS, including Linux):
LASERCUBE_ENGINE=target/release/lasercube-control \
  shell/target/release/lasercube-shell --self-test --port 18765 --osc-port 19000
```

Package: `scripts/package-macos.sh` (on a Mac) or `scripts/package-windows.ps1`
(needs Inno Setup 6 for the installer). Smoke tests: `scripts/smoke-native.sh`
and `scripts/smoke-native.ps1`.

Shell options: `--self-test` (start, check Host guard, blackout, quit through
the pipe, check the port closed), `--headless` (start and block, used for the
kill test), `--port`, `--osc-port`, `--version`. `--allow-usb` is refused.
Environment: `LASERCUBE_ENGINE` (engine path), `LASERCUBE_PORT`,
`LASERCUBE_OSC_PORT`.

## CI

`.github/workflows/native-apps.yml` runs on pushes to `main` and `claude/**`
and on demand, on `macos-latest` and `windows-latest`: shell clippy and tests,
release builds, packaging, then the smoke tests against the packaged DMG,
zip and installer (self-test, kill test with orphan check, engine-only check,
silent install and uninstall on Windows). Artifacts are kept 14 days.
`release.yml` publishes the same files plus `SHA256SUMS.txt` on `v*` tags.

## Signing and notarization

Empty secrets mean unsigned / ad-hoc, which is the current state. Add these
repository secrets later to sign:

| Secret | Use |
|---|---|
| `MACOS_CERT_P12_BASE64`, `MACOS_CERT_PASSWORD` | Developer ID Application certificate, imported into a temporary keychain |
| `MACOS_SIGN_IDENTITY` | e.g. `Developer ID Application: Name (TEAMID)`; turns on hardened runtime |
| `APPLE_NOTARY_APPLE_ID`, `APPLE_NOTARY_PASSWORD`, `APPLE_NOTARY_TEAM_ID` | `notarytool` submit and staple the DMG |
| `WINDOWS_SIGN_CMD` | command that signs one file (`{file}` placeholder), see `scripts/package-windows.ps1` |

## Where this differs from the plan

- Stdin watch is opt-in (`LASERCUBE_SUPERVISOR_STDIN=watch`, set by the shell)
  instead of default, so terminal runs with stdin at `/dev/null` keep working.
- Minimize-while-armed blackout is detected by the 250 ms poll rather than a
  native minimize event.
- No App Nap activity assertion. Qualify macOS sleep and wake behavior with the hardware checklist before live use.
- No separate Laser Forge launch entry yet; Forge is reached from the
  console's mode switch.

## Verified so far

- Linux: shell unit tests, `--self-test` and the `--headless` kill test
  against the real engine (port closed 21 ms after `kill -9`, no orphan).
- Shell type-checks and passes clippy `-D warnings` for
  `x86_64-pc-windows-msvc` and `aarch64-apple-darwin`.
- The Windows Source menu (named Mode until 12-23) is covered by the device-free round trip test
  on the Windows CI runner; nobody has clicked it in a real window on this line yet.
- The window, tray, dialogs, installer and DMG are exercised only by the
  Windows and macOS CI runners; nobody has clicked through them on a real
  Windows PC or Mac yet. Nothing was run against a physical LaserCube.
