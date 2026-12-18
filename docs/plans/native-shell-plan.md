# Plan: native application shell for Windows and macOS

Date: 2026-12-18. Status: plan only. No shell code, no runtime changes.
Scope: a native window, tray, and installable app around the existing operator console for Dave's LaserCube 1.2W Gen 1 USB (`S/N LC207200086`, firmware 3.7). Live emission stays unverified. This document does not authorize hardware output.

The shell is a host for the console that already exists. It is not a second safety filter, a second USB stack, or an updater.

## Grounding (what the repo does today)

Facts below are from the tree this plan was written against. Later phases must re-read these files before coding, because the constants are the safety contract.

| Fact | Where it lives |
|---|---|
| Engine is Rust edition 2021. Direct dependencies are `laser-dac` 0.14.2 (features `lasercube-usb` and `helios` only), `clap`, `cpal`, `ctrlc`, `env_logger`, `jpeg-decoder`, `log`, `midir`, `serde`, `serde_json`. There is no tokio, async-std, or other async runtime in the engine. | `Cargo.toml`, `docs/V1-ARCHITECTURE.md` |
| USB goes through `rusb` 0.9 with `features = ["vendored"]` on macOS and Windows (vendored libusb 1.0.27). The shell must not link Homebrew libusb, and must not link libusb at all. | `vendor/laser-dac/Cargo.toml`, `docs/V1-ARCHITECTURE.md` |
| Operator UI is one HTML document, `include_str!`'d into the binary, viewport-locked: `html, body { height: 100%; overflow: hidden }`, `.shell { height: 100dvh }`. Internal panels may scroll. The page itself must not. | `src/ui/index.html` |
| HTTP and OSC bind to loopback only: `TcpListener::bind(127.0.0.1:{port})`, OSC `127.0.0.1:{osc_port}`. Default ports 8765 and 9000. | `src/main.rs`, `src/server.rs` (`run_server`) |
| Every request passes `check_request`. `Host` must be `127.0.0.1:{port}` or `localhost:{port}` (plus `--allow-host`, refused together with `--allow-usb`). POST also needs `Origin: http://{that host}` and `Content-Type: application/json`. `POST /api/blackout` and `POST /api/disarm` are always exempt. Both call `blackout_by` (hard blackout: disarm, `SET_OUTPUT(0)`, abort a burn). | `src/server.rs` `check_request` |
| UI heartbeat: the page `POST`s `/api/heartbeat` every 250 ms. Spec: beam out within 1.5 s of the last heartbeat the UI sent (`WATCHDOG_SPEC`). The trip threshold is 1230 ms after the last heartbeat received (`WATCHDOG_TIMEOUT`), so a lost interval plus one 10 ms poll still lands inside 1.5 s. The watchdog runs on its own thread and only while the output is not `Disarmed` (`is_armed()` is "not Disarmed", so it covers `Armed` and `LaserOn`). A blocking `prompt()` is already banned in the page because it stalls this timer. | `src/server.rs` constants, `src/ui/index.html` |
| `serve --supervised` (T165) is an opt-in second process. The parent spawns this same binary with `--supervisor-child`, watches stdout heartbeats from the feeder (every 100 ms, kill after 1000 ms of silence, 15 s grace before the first beat), and on a fault `SIGKILL`s / `TerminateProcess`es the child, waits up to 2 s for USB release, then opens Interface 0 only and runs `SET_OUTPUT(0)`, ring clear `0x8D`, and `0x81` read-back (`safe_off`, up to 5 s). In `--allow-usb` mode that `safe_off` also runs after a clean shutdown. A missing cube raises the PRESS E-STOP alarm only when the ending was a fault or the child had to be killed (`strict`). It never sends `SET_OUTPUT(1)` and never restarts the child. `Report::exit_code` is `99` if the alarm fired, else `70` if the ending was a fault or `killed` is set, else `0`. A Shutdown that had to kill the child is still exit `70`. | `src/supervisor.rs` |
| The child watches its stdin. The parent never writes that pipe. EOF means the parent is gone: hard blackout, USB release, exit `75` (`EXIT_SUPERVISOR_LOST`). The child does not keep serving unsupervised. | `src/server.rs` `start_supervisor_link` |
| Exit codes: `0` clean, `70` (`EXIT_SERVER_FAULT`) server died and the cube was verified off or the run was simulator-only, `99` (`EXIT_PRESS_ESTOP`) output could not be verified off. The `99` path prints the PRESS E-STOP banner and does not restart anything. | `src/supervisor.rs` |
| Operator shutdown today is Ctrl+C in the supervisor, which sets a flag, closes the child's link, waits up to 3 s (`SHUTDOWN_WAIT`) but aborts that wait after 1 s of missed beats, then kills if needed. A child exit during that flag is a clean shutdown, not a fault. | `src/supervisor.rs` `run_supervised`, `wait_exit_while_beating`, `classify_exit` |
| The supervisor does **not** watch its own parent. Stdin of the supervisor process is unused. A GUI that dies will orphan `serve --supervised` unless Phase 0 adds that. | `src/supervisor.rs` `run_supervised` |
| Firmware 3.7 boots `output_enabled = 1`. Every USB connect and every disarm/blackout sends `SET_OUTPUT(0)`. Reconnect (T47) stays on and always returns `Disarmed`. A killed server does not by itself darken the cube: something still running has to claim Interface 0 after the kill. OS service restart does not do that. | `docs/V1-ARCHITECTURE.md`, `docs/research/gen1-server-hang-keep-dark-watchdog.md` (T163) |
| `PAUSE.json` is the one hardware lock. Missing or unreadable counts as locked when `--allow-usb` is set. The simulator is never locked. The shell must not write, delete, or invent a second lock. | `src/main.rs` `pause` command, `AGENTS.md` |
| Double-click packaging (T84) is a script, not a supervisor. The macOS `.app` `launch` script `nohup`s `serve` with stdin `/dev/null` and then `open`s the URL in the system browser. The `.app` process exits. Closing the browser does not run `safe_off`. `--supervised` is not passed. The Windows `Launch LaserCube Control.cmd` runs `serve` in the foreground without `--supervised`; the comment tells the operator to close the window or press Ctrl+C. Both launchers are simulator-only. USB is a separate terminal command, and the manual uses port 8766 for that so it does not collide with the simulator. | `.github/workflows/release.yml`, `docs/OPERATOR.md` |
| Distribution today is unsigned on purpose for v1.0 (T86): ad-hoc `codesign -s -` on the `.app`, unsigned Windows exe, install via `curl` / `gh` so quarantine and Mark of the Web never attach, documented Open Anyway / Run anyway for browser downloads. Paid signing is Apple Developer ID plus notarization first (99 USD/yr), then Azure Artifact Signing Basic (9.99 USD/mo) or a SignPath Foundation application. No EV certificate. | `docs/research/v1-distribution-without-paid-signing.md` |
| Updates (T185, task T189 still open): minisign over `SHA256SUMS.txt`, public key in the binary, opt-in passive badge that never downloads or restarts, off unless the operator turns it on. No self-updater in v1.0. An updater must refuse while any `serve` or `serve --supervised` from that install is alive, because killing a supervised server is a fault and can end at exit `99`. | `docs/research/v1-packaged-app-updates.md`, `TASKS.md` T189 |

Two heartbeats, and they must stay different:

1. **UI heartbeat** (page to engine, 250 ms, 1230 ms trip, 1.5 s spec). Proves the operator console's JavaScript is alive. The shell must not synthesize this.
2. **Supervisor heartbeat** (feeder to parent process, 100 ms, 1000 ms kill). Proves the safety loop is alive, then kills and runs `safe_off`. The shell must not sit inside this loop.

## 1. Windows Native Shell Evaluation

The Windows host that matters is Nick's PC (`DESKTOP-OAURU90`): Windows, libusbK, the Gen 1 on USB, Tailscale/RustDesk for remote view. The shell has to be an interactive user-session process. A Windows Service is the wrong shape (Session 0, no tray, no WebView, and T163 R3: a service restart never darkens the cube).

### 1.1 Tauri v2

Tauri v2 is a Rust host around the system WebView (WebView2 on Windows), with a window, a tray API, and a sidecar API. The window can load `http://127.0.0.1:8765` directly. That URL is the only one that satisfies `check_request`: a `tauri://` or custom-protocol origin would 403 every POST from the page, including arm and heartbeat. Blackout would still work, because it is exempt, which is a trap: the console would look alive and then fail on the first real command.

Fit:

- WebView2 is the same engine as Edge. `100dvh` and `overflow: hidden` work in current Evergreen WebView2. The shell adds no browser chrome, which matches the viewport-locked console better than launching Edge.
- Tray, menu, and single-instance helpers exist as plugins. Autostart exists and writes the per-user Run key. We would still have to refuse its default "restore last args" behavior so a login start cannot grow `--allow-usb`.
- The sidecar API can spawn `lasercube-control.exe serve --supervised`. That is the shape section 4 requires.
- Installer weight, beyond our exe, is typically a few megabytes to the low teens, plus the WebView2 Evergreen bootstrapper (a small download, not the ~150 MB fixed runtime). These are published packaging ranges, not measurements from this repo. Phase 1 measures them on a `windows-latest` artifact and on Nick's PC.
- Idle RAM is dominated by the WebView2 renderer process, commonly well under Electron. Measure it. Do not quote a budget as a guarantee until that measurement exists.

Costs:

- Tauri's own process uses tokio. That is acceptable only while tokio stays in the shell and the engine `Cargo.toml` stays free of it. Tauri commands (in-process Rust calls from the page) are the wrong direction: they pull UI work into a process that people will be tempted to merge with the engine. Section 4 forbids that merge.
- The app build wants a Node toolchain and a `frontendDist`, even if the dist is a one-line file, for a UI we already compile into the engine with `include_str!`. That second toolchain is ongoing CI and review cost for no second UI.
- `tauri-plugin-updater` signs and swaps the app bundle. T185/T189 already rejected a self-updater. The plugin stays off, including its keys and its endpoints. The passive badge, when T189 lands, stays inside the engine and the existing page.
- `WM_QUERYENDSESSION` / `WM_ENDSESSION` are not a Tauri feature we can assume. Phase 1 has to prove the process gets them and runs the shutdown in section 1.7 before the OS hits `WaitToKillAppTimeout`. If the event is swallowed, Tauri is the wrong host even if the window looks right.

Verdict: a workable host if the engine is a sidecar, the window URL is loopback HTTP, and the updater is absent. Heavier than a raw WebView2 window, mostly because of the framework and the Node build, not because of the webview.

### 1.2 Electron

Electron is a Chromium plus Node runtime with a mature tray, `setLoginItemSettings`, `BrowserWindow` `backgroundThrottling`, and `before-quit` / `window-all-closed`. It can load `http://127.0.0.1:8765` and spawn the engine as a child. The safety process split is possible.

It is still a poor fit for this repo:

- A current Electron Windows build is a Chromium distribution. Installers in the 80 to 150 MB range and idle footprints of a few hundred MB are normal for a one-window app. The console is a local 60 Hz view of a point stream the engine already serves. Paying Chromium's size to avoid the system webview does not make `SET_OUTPUT(0)` more reliable.
- Node beside the page's own JavaScript is a second untrusted-looking runtime in a Class 4 control surface, with a large dependency update stream. The engine was kept on a small crate list for the opposite reason.
- `electron-updater` and Squirrel restart the app. That collides with T165 (a supervised exit is a fault, never an automatic restart) and with T185 (no update while `serve` is alive, no auto-restart at all).
- SmartScreen and Smart App Control treat an unsigned Electron exe the same as our unsigned exe, except the file is larger and the hash changes every release, so reputation never carries (T86). Bundled Chromium does not buy trust.
- `backgroundThrottling: false` is the one Electron knob that looks like a safety feature. It keeps page timers alive while the window is hidden, which would also let a hidden console keep the laser up. Section 1.7 does not want that. We black out before the window is allowed to disappear while output is live. We do not need Electron to get that behavior.

Verdict: reject. Revisit only if WebView2 on Nick's PC cannot host the console, which Phase 1 checks before any Electron experiment.

### 1.3 Plain Win32, WinUI 3, or a minimal Rust WebView2 host

Three different "native" Windows hosts:

| Host | What it is | Fit |
|---|---|---|
| Win32 + WebView2 (`WebView2Loader`, `CreateCoreWebView2Environment`) | A window procedure, `Shell_NotifyIcon`, and a WebView2 controller. A few thousand lines of C or Rust `windows-sys`. | The lifecycle hooks we need are ordinary window messages. Smallest dependency story. Two languages if the shell is C and the engine is Rust. |
| WinUI 3 (Windows App SDK) | Packaged or unpackaged WinUI, WebView2 via the XAML control. | MSIX / Store packaging is already ruled out for this USB tool (T86 option G: libusbK/WinUSB does not belong in a Store sandbox). Unpackaged WinUI still needs the Windows App SDK bootstrap, another installer, and more CI, for a UI that is the existing HTML page. No gain on `WM_ENDSESSION`. |
| Rust `tao` + `wry` | The windowing and webview crates Tauri v2 is built on, without Tauri's commands, plugins, updater, or Node frontend. WebView2 on Windows, WKWebView on macOS. | One shell crate for both desktops. No async runtime required in the shell (`tao` is an event loop). Engine `Cargo.toml` stays untouched. The open risk is whether `tao` delivers `WM_QUERYENDSESSION`, `WM_ENDSESSION`, and the macOS terminate callbacks. That is a spike, not a guess. |

WinUI 3 is out. The choice on Windows is raw WebView2 versus `tao`+`wry`, decided by the Phase 1 spike (section 5). Both load the loopback console. Both leave `lasercube-control.exe` as a console-subsystem binary so `pause`, `probe-info`, `walkthrough`, and a terminal `serve --allow-usb` keep their stdout. The shell is a second binary with the Windows GUI subsystem, so double-click does not flash a console.

WebView2 runtime: use the Evergreen runtime, which current Windows 11 installs include and Windows 10 often needs as a one-time component. Do not embed the fixed-version runtime in the zip. Phase 1 records whether Nick's PC already has Evergreen. If it does not, the installer note is the same kind of documented one-time step as Zadig, not a private Chromium copy.

### 1.4 Tray

Required tray behavior, whichever host wins:

| Item | Behavior |
|---|---|
| Icon | Driven by `GET /api/state`: disarmed, armed, laser on, fault, hardware-locked. Poll on a native timer (about 4 times a second is enough; the page already polls faster). A failed poll is a visible fault state, not a stale "disarmed" icon. |
| Show | Restore and focus the window. |
| Hide | Section 1.7. Never a silent hide while the state is `Armed` or `LaserOn`. |
| BLACKOUT | `POST /api/blackout` from the shell's own HTTP client. The route is CSRF-exempt, so it works when the page is frozen, and it is a hard `SET_OUTPUT(0)`, not the soft blank (`POST /api/blank` leaves output enabled and must not be wired to the tray). |
| Quit | Section 1.7 full shutdown. Quit is a different menu item from Hide, with different wording. |
| Absent on purpose | No ARM, no LASER ON, no dimmer, no cue, no "enable USB" without the confirmation in section 5. The tray is a stop and a status light. |

The native client sets `Host` itself. It does not need to be a browser. It must not send `/api/heartbeat`.

### 1.5 Start on login

Default is off. An opt-in may be added in Phase 1 only under these rules.

| Mechanism | What it actually does | Use it? |
|---|---|---|
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | Starts the shell in the user session at logon. No admin. Easy to inspect and delete. | Acceptable implementation of the opt-in. |
| Startup folder shortcut | Same session, visible in Explorer, same result. | Also acceptable, and easier for Nick to remove by hand. Prefer this if we want the switch to be obvious. |
| Task Scheduler at logon | Can delay for USB enumeration, can run elevated, can restart on failure. | A short logon delay (on the order of 10 s) is reasonable so the shell does not race the USB stack. **Restart on failure stays off.** Elevation stays off. |
| Task Scheduler at startup, or a Windows Service | Can run before an interactive session, or restart forever. | Out. T163 R3: restarting a process does not darken the cube, and a pre-logon process cannot show the console or the E-stop dialog. |

The login command line is the shell with no extra arguments. That starts `serve --supervised` in simulator mode. It does not pass `--allow-usb`, even if the previous session was a USB session. "Last mode" is not a saved setting. Firmware boots with `output_enabled = 1`; an unattended connect at logon is a light risk until `SET_OUTPUT(0)` lands, so logon never connects USB.

Login also does not arm. The engine already boots `Disarmed` and the UI watchdog is idle until something arms. The shell adds no code path that calls `/api/arm` or `/api/usb/connect`.

T47 auto-reconnect is inside a running server. It is not a cross-boot feature, and the shell must not wrap it in a scheduler restart.

### 1.6 Shutdown: close, quit, logoff, kill

Today's Windows `.cmd` launcher has one shutdown: the console window's Ctrl+C, which runs the server's handler (blackout, USB disconnect, exit 0) only when `--supervised` is **not** in use. A native shell around `--supervised` has four different events. They must not share one "kill the process" implementation.

| Event | Operator meaning | Required behavior |
|---|---|---|
| Close button, Hide, minimize | "Get the window out of the way." | Read `/api/state`. If the state is `Disarmed`, hide the window and leave the server up. The tray remains. If the state is `Armed` or `LaserOn`, `POST /api/blackout` and wait until the state is `Disarmed` (or the POST failed, in which case stay visible and show the error) before hiding. A hidden or occluded WebView2 throttles timers; the 250 ms heartbeat must not be what stands between a tucked-away window and a lit cube. |
| Quit (tray item only) | "Stop the program." | Close the supervisor's stdin (Phase 0). Wait for the supervisor to exit. Do not `TerminateProcess` the supervisor while it might still be inside `safe_off`. Then exit the shell. Alt+F4 and the window's close button are the Hide row, not Quit. |
| `WM_QUERYENDSESSION` then `WM_ENDSESSION` (logoff, restart, shutdown) | The OS is about to kill the session. | Return so shutdown may proceed, call `ShutdownBlockReasonCreate` with a short reason ("Turning laser output off"), and run the same stdin-close shutdown on a **fast** supervisor budget: one alarm line, no 10 by 1 s banner loop (`ALARM_REPEATS` is 10). Target: supervisor finished within 5 s. Worst path today is about 1 s of silence plus 2 s kill wait plus up to 5 s `safe_off`, and the banner loop is another 10 s. That loop must not run during session end. Write the result, including exit `99`, to the log the next launch will show. A dialog during logoff is not reliable. |
| Shell process killed (`TerminateProcess`, Task Manager) | No window message. | The OS closes the shell's handles. The supervisor, still alive, sees stdin EOF and runs the shutdown path. In `--allow-usb` mode that path always finishes with `safe_off`, including when the child exits on its own. This is why the supervisor is not in a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: that flag kills the supervisor in the same blow and nobody claims Interface 0. |
| Child server killed, shell still up | Server crash or Task Manager on the engine. | Existing T165 behavior: supervisor treats non-zero death as a fault, kills if needed, `safe_off`, exits `70` or `99`. The shell shows that and does not respawn. |
| Whole tree killed, or bugcheck | No user-mode code runs. | Same residual as today. T163 R2 (USB line-break watchdog) and the physical E-stop cover it. The shell must not claim otherwise. |

`POST /api/blackout` from the close button is the fast path while the server is healthy. The supervisor path is the one that still works when the server is hung: kill, wait, then `safe_off`. Hide/close uses the HTTP blackout because the process is staying up. Quit and logoff use the supervisor because the process is going away.

Ctrl+C in a terminal `serve --supervised` stays as it is. The shell does not own that process.

## 2. macOS Native Shell Evaluation

Mickey is the build machine (Apple silicon, macOS 27) and a simulator host. The `.app` already exists. The shell replaces the `launch` script as `CFBundleExecutable`. The engine binary stays at `Contents/MacOS/lasercube-control` so the Terminal USB command in `docs/OPERATOR.md` still works. Bundle id stays `com.davehomeassist.lasercube-control`.

### 2.1 Tauri v2

On macOS, Tauri's webview is WKWebView, which is on the OS. No extra runtime download. `100dvh` is fine in the WebKit that ships with macOS 13 and later (the current `LSMinimumSystemVersion`).

The same rules as Windows apply: load `http://127.0.0.1:{port}`, sidecar the engine, leave the updater plugin out, keep tokio out of the engine. Tray maps to `NSStatusItem`. Activation policy is settable, but `applicationShouldTerminate` and `applicationShouldTerminateAfterLastWindowClosed` need the same spike as `WM_ENDSESSION`. If closing the last window quits the process, we have failed the close-versus-quit split.

Ad-hoc `codesign --force --deep --sign -` plus `codesign --verify --deep --strict` already runs in `release.yml`. A Tauri bundle must go through that same step after any strip. Tauri's generated bundle id must be overridden to the existing one so we do not split TCC identity (microphone, system audio, local network) across two ids.

Verdict: same as Windows. Capable, more framework than the job, acceptable only as a sidecar host with the updater compiled out.

### 2.2 Electron

Same rejection as section 1.2. Additional macOS costs: a second non-AppKit activation policy to keep aligned with the Dock rules below, a fat Chromium `.app` that makes the ad-hoc signature and the future notarization staple slower and larger, and Electron's login item, which must not be allowed to persist `--allow-usb`. Gatekeeper does not treat Electron as more trusted than our ad-hoc `.app`.

### 2.3 Swift / AppKit (`WKWebView`)

A small AppKit app is the macOS-native version of the Win32 host:

- `WKWebView` pointed at the loopback console.
- `NSStatusItem` for the menu bar icon, status, Show, Hide, BLACKOUT, Quit.
- `NSApp.setActivationPolicy(.regular)` while the window is on screen, `.accessory` while it is tucked away (section 2.5).
- `applicationShouldTerminateAfterLastWindowClosed` returns false, so the close button hides and does not quit.
- `applicationShouldTerminate` returns `.terminateLater`, runs the supervisor shutdown, then replies. Cmd+Q and the menu Quit share that path.
- `ProcessInfo.beginActivity` for the lifetime of the child, so App Nap does not freeze the shell while it holds the supervisor's stdin. Use `.userInitiatedAllowingIdleSystemSleep` while the engine is `Disarmed` (stay scheduled, still allow idle sleep). Raise it to `.userInitiated` while the state is `Armed` or `LaserOn`, so idle sleep does not drop a live USB session. End the activity when the supervisor exits. The supervisor itself is a normal child process, so App Nap is the shell's problem, not the supervisor's.
- A native alert for the PRESS E-STOP banner when the supervisor exits `99`.

This is the best macOS lifecycle fit. The cost is a second language and a second implementation of the hide/blackout/quit rules that the Windows shell also has. Those rules drifting apart is a safety bug, not a polish bug. Swift is the fallback if the shared Rust host cannot see `applicationShouldTerminate`, not the first choice, because Windows still needs a shell and the behavior has to match.

The Swift app must not link libusb. USB stays in the Rust child. Info.plist keeps the existing usage strings (`NSLocalNetworkUsageDescription`, `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription`). Once the `.app` is the responsible process, TCC prompts attach to LaserCube Control rather than to Terminal. Ad-hoc signatures do not keep a stable designated requirement, so those prompts can return on every build (already called out for audio in `docs/research/v1-5-audio-reactive-stack-and-latency.md`). Expected, and another reason the $0 path stays "known operators" until Developer ID exists.

### 2.4 Menu bar

Same table as the Windows tray (section 1.4), with these macOS specifics:

- The status item is visible in both activation policies, including accessory. It is the way back to the window when there is no Dock icon.
- BLACKOUT is on the status menu and is the same exempt `POST /api/blackout`.
- Quit on the status menu runs `applicationShouldTerminate`, not `exit(0)`.
- No ARM item.

### 2.5 Dock icon

`LSUIElement` = true in Info.plist would hide the Dock icon for the life of the app and make the console harder to find while the operator is projecting. Do not set it.

| Window | Policy | Dock |
|---|---|---|
| Visible | `.regular` | Icon present, Cmd-Tab works, the console is an ordinary app. |
| Hidden, output disarmed | `.accessory` | No Dock icon. Menu bar item stays. This is the "tucked away" simulator. |
| Hidden while arming or laser on | Must not happen. Section 1.6 blackout-before-hide runs first. |

Force Quit in the Apple menu still lists accessory apps. Force Quit is kill, not `applicationShouldTerminate`. The stdin pipe is what turns that into a blackout (section 2.6).

### 2.6 Shutdown: close, Cmd+Q, force quit

| Event | Required behavior |
|---|---|
| Close button, Hide | Same rule as Windows: blackout first if not `Disarmed`, then hide, policy to accessory, server stays up. `applicationShouldTerminateAfterLastWindowClosed` is false. |
| Cmd+Q, menu Quit, status-item Quit | `applicationShouldTerminate`: `.terminateLater`, close supervisor stdin, wait, surface exit `99` as a modal, then reply `.terminateNow`. One path, three menus. |
| Log out / shut down | AppKit delivers terminate. Use the fast budget from section 1.6. `beginActivity` does not outlive a kill, so this handler has to finish `safe_off` itself by waiting on the supervisor. |
| Force Quit, `kill -9`, shell crash | No terminate callback. The kernel closes the pipe. The supervisor runs shutdown and `safe_off`. The shell cannot show a dialog. Next launch reads the exit record. |
| `kill` of the engine only | Existing supervisor fault path, exit `70` or `99`, no restart. |

The current `launch` script is the behavior this replaces: `nohup`, stdin `/dev/null`, `open` the browser, parent gone. A shell that detaches the engine the same way fails the crash rule. Phase 1 deletes that detach.

## 3. Cross-Platform Tradeoffs

Figures in the size and RAM columns are planning ranges from how these stacks are packaged in general. They are not measurements of this repository. Phase 1 fills the "measured" column from `release.yml` artifacts before any of them is treated as a decision.

| | Tauri v2 sidecar | Electron sidecar | Rust `tao` + `wry` sidecar | Swift WKWebView (macOS) + Win32 WebView2 (Windows) |
|---|---|---|---|---|
| Extra binary / installer weight | Typically under ~15 MB for the host, plus WebView2 bootstrapper on Windows. macOS uses system WebKit. | Typically ~80 to 150 MB installed, Chromium bundled on both OSes. | A few MB for the host on top of today's engine binary. Same WebView dependency as Tauri. | A few MB per host. Two codebases. |
| Idle RAM | WebView2 or WKWebView process, plus a small Rust host. Expect a clear win over Electron. Measure. | Highest. A one-window Electron app is often a few hundred MB before the engine. | Same webview cost as Tauri, less framework. | Same webview cost. |
| Live RAM (console polling, canvas) | Dominated by the webview, same page we already ship. The engine's footprint does not move if it stays a child. | Webview cost plus Chromium overhead on top of the engine. | Same as Tauri's webview column. | Same. |
| WebView dependency | Windows: Evergreen WebView2 (in box on current Windows 11, install on Windows 10). macOS: WKWebView. | None beyond the app. Also no security updates except by shipping a new Electron. | Same as Tauri. | Same as Tauri, split by language. |
| Build / CI | `macos-latest` and `windows-latest`, Rust plus Node, WebView2 SDK on Windows. Extra frontend project. | Node, electron-builder, large caches, both runners. | Rust only, on the runners `release.yml` already uses. WebView2 SDK on Windows. No Node. | macOS job needs Swift/Xcode (present on `macos-latest`). Windows job is MSVC plus WebView2. Two PRs worth of behavior to keep in lockstep. |
| Distribution, $0 path (T86) | Ad-hoc deep-sign the `.app`. Unsigned shell exe hits SmartScreen / Smart App Control the same way the engine does. | Same trust outcome, larger unsigned payload, worse reputation story (hash changes every release, T86). | Same as Tauri's trust column. Smallest unsigned file to explain. | Same. |
| Homebrew Cask | Cask installs the `.app` or the zip. `brew`'s download is a curl-style path and usually avoids quarantine. It does not notarize. | Possible, and the cask is huge. | Good fit for the `.dmg` we already build. | Same `.dmg`. |
| winget | Manifest in `winget-pkgs` points at the GitHub zip and a SHA256. winget does not check minisign. | Same, with a heavier installer. | Same. | Same. |
| Authenticode / SmartScreen | Unsigned until Dave pays for Azure Artifact Signing or SignPath (T86). A GUI double-click will show the prompt more often than the CLI does. Smart App Control in enforcement blocks unsigned code with no Run anyway. Still an open check on Nick's PC. | Identical trust, easier to look like a random large binary. | Identical trust. | Identical trust. |
| Apple Developer ID + notarization | Required later for strangers (T86, 99 USD/yr). Hardened runtime, `notarytool`, staple the dmg. Sign both Mach-Os. | Same, more binaries inside the bundle. | Same. Static vendored libusb means no extra dylib to sign in the engine. | Same. The Swift host and the Rust engine must share the Developer ID team. |
| T189 minisign | Host updater must stay off. Checksums cover the new artifacts once they are in `SHA256SUMS.txt`. The badge stays the engine's, off by default, and never restarts a supervised serve. | electron-updater conflicts with that. Leave it out. | No updater surface to disable. Easiest match. | No updater surface. |

How this meets the existing research, in one place:

- T86 option A remains the v1.0 release of the shell. A native window does not create a new reason to buy a certificate. It does make the SmartScreen prompt more visible, so the README "More info, Run anyway" text has to name the shell exe, and Nick's Smart App Control mode should be checked before the shell is the only way to start a show.
- T86's paid order is unchanged when the time comes: Apple Developer ID and notarization first, then Azure Artifact Signing or SignPath, no EV, no Microsoft Store.
- T189's minisign signature is the authenticity check. Homebrew and winget are convenience. They are not a substitute for that signature, and they are not a substitute for Gatekeeper or SmartScreen.
- A shell auto-updater (Tauri, Sparkle, WinSparkle, Squirrel, electron-updater) restarts a process tree that T165 refuses to restart, and T185 forbids the update while `serve` is alive. Phase 2 may show the passive badge. It does not download.

## 4. Shell-to-Engine Communication

### 4.1 Sidecar: the shell is the parent of `serve --supervised`

```
LaserCube shell (window, tray, menu bar)
    holds the write end of the supervisor's stdin
    loads http://127.0.0.1:<port> in the system webview
    └── lasercube-control serve --supervised      (existing parent, T165)
            stdin/stdout pipes, heartbeat every 100 ms
            └── lasercube-control ... --supervisor-child
                    UI heartbeat watchdog (250 ms / 1230 ms)
                    SafetyFilter, PAUSE.json, USB, OSC :9000
```

The shell spawns the sibling binary, not whatever `lasercube-control` is on `PATH`. Arguments on a normal start: `serve --port <port> --osc-port <osc> --supervised`. No `--allow-usb`. The supervisor re-execs itself via `current_exe()` and `child_args`, which already preserves the rest of the command line, including `--lock-dir` if we ever pass it. Default lock resolution stays `$LASERCUBE_LOCK_DIR`, then the nearest `PAUSE.json`, then the repo root.

Phase 0 makes supervisor stdin EOF mean the same thing Ctrl+C means today: set the shutdown flag, close the child's link, wait, then run the same ending `supervise` already runs (including `safe_off` whenever `--allow-usb` was set). `classify_exit` already reports `Ending::Shutdown` once the flag is set, including when the child exits `75`. Until that stdin watch exists, a shell crash orphans a live server, and this architecture is not safe to ship.

What this preserves:

- **WebView freeze.** WKWebView and WebView2 run the page in another process, but a bug in the host can still wedge the shell. The feeder, the 1230 ms watchdog thread, and the USB handle live in the grandchild. A frozen shell stops being the parent; Phase 0 turns that into a blackout. A frozen page, with the shell still up, stops sending `/api/heartbeat`, and the existing watchdog blacks out within the 1.5 s spec. Nobody in the shell fakes that POST.
- **Hung engine.** Unchanged T165: missed supervisor beats, kill, wait for the interface, `safe_off`, exit `70` or `99`. The shell displays the code and does not spawn a replacement. T163 is explicit that a second claim on Interface 0 is not reliable while the hung process holds it (exclusive on macOS, racy on libusbK). The shell must not open the device "to help".
- **`--allow-usb`, `PAUSE.json`, CLI.** The flag, the lock file, `pause set|clear|status`, `probe-info`, and `walkthrough` stay on the console binary. The shell never writes `PAUSE.json` and never calls `Stream::open`. Probe stays read-only on Interface 0 because the shell never probes.
- **Remote browser and Playwright.** The listener remains `127.0.0.1`. `scripts/ui_acceptance.js` and a normal browser keep working against the engine with no shell at all. The webview is an extra client of the same origin, so `check_request` passes. `--allow-host` stays simulator-only and is not something the shell turns on by itself.
- **OSC, Companion, QLab, Millumin.** Still UDP `127.0.0.1:9000` inside the server. The shell does not bind 9000.

Single instance: if something is already answering `/api/state` on the chosen port and this shell did not spawn it, the shell does not spawn a second supervisor and does not kill the stranger on Quit. It can show the page and it can `POST /api/blackout` (exempt, safe direction). Taking ownership of an unsupervised server would mean a crash of the shell could not stop it, which is the failure mode Phase 0 exists to close. Walkthroughs already refuse port 8765, so a collision on 8765 is another operator console, not a walkthrough.

USB from the shell, when we add it, is a restart, not a flag flip. The running server has no runtime switch for `allow_usb`. The operator confirms in a dialog that names the keys, the E-stop, and OD4+ eyewear. The shell blacks out, waits for the supervisor to exit, and spawns `serve --supervised --allow-usb`. The new process boots `Disarmed` and sends `SET_OUTPUT(0)` on connect. Login and double-click never take this branch. A saved preference must not take it either.

### 4.2 In-process embedding

In-process means the webview host and the engine share an address space: Tauri commands that call `SafetyFilter` directly, or `wry` started on a thread inside `run_server`.

That layout fights the reason T165 exists.

- The UI watchdog and the feeder are in the hung process today, which is why a parent has to kill first and only then claim USB. Folding the shell into the server puts the webview host in the process that must be killed. Folding the server into the shell puts USB in the process a WebView deadlock can freeze. Either way, `safe_off` no longer has a live process to run in after the kill.
- `ctrlc::set_handler` can be installed once per process. The supervisor and the server each install one today, in different processes. One process cannot host both roles and keep both handlers.
- A Windows GUI subsystem on `lasercube-control.exe` would break CLI stdout for `pause` and `probe-info` unless we grow `AttachConsole` logic the console binary does not need. A separate shell binary avoids that.
- Tokio in-process with the feeder is a new way to stall a thread that the architecture doc keeps free of an async runtime. Even a careful "tokio only on the UI thread" story is one `block_on` away from the safety loop. The engine crate stays sync.
- `check_request` assumes the operator UI is a web page talking HTTP. In-process commands are a second API the CSRF guard does not see. Every new command is a new way to arm that the exempt-blackout rule does not cover.

Tauri commands can still be used later for window chrome ("hide", "quit") inside the shell process. They do not cross into the engine.

### 4.3 What the shell may say

| Call | Allowed from the shell | Notes |
|---|---|---|
| Navigate the webview to `http://127.0.0.1:{port}/` | Yes | Only after `/api/state` returns. Not `file://`, not a custom scheme, not a virtual host. Those origins fail `check_request`. |
| `GET /api/state`, `GET /api/live` | Yes | Tray and the exit-99 record. |
| `POST /api/blackout` | Yes | Hide-while-live, and the tray item. |
| `POST /api/disarm` | Yes, same effect | One of them is enough. Wire blackout. |
| `POST /api/heartbeat` | No | Would keep a dead page looking alive and defeat the 1.5 s spec. |
| `POST /api/arm`, `/api/blank`, `/api/usb/connect`, `/api/unlock` | No | Arming stays on the page, where the heartbeat is running, behind `PAUSE.json` and the two-step control. |
| USB, libusb, `SET_OUTPUT` | No | Engine and supervisor only. |
| Write `PAUSE.json` | No | `lasercube-control pause` only. |

## 5. Recommended Option and Phased Approach

### 5.1 Recommendation

Build a **thin sidecar shell**: a new GUI binary, Windows and macOS, that spawns the existing `lasercube-control serve --supervised` and holds that process's stdin. The window is the system webview pointed at `http://127.0.0.1:{port}`. The engine crate, its `Cargo.toml`, the safety filter, and the USB stack stay where they are.

**First host to try: Rust `tao` + `wry`, one crate, both operating systems.** It is the WebView2 and WKWebView stack Tauri uses, without Node, without tokio in the engine, and without an updater. Phase 1 starts with a short spike that logs whether the process actually observes `WM_QUERYENDSESSION`, `WM_ENDSESSION`, `applicationShouldTerminate`, and last-window-close. If a hook is missing, keep `wry` for the window and add a small Win32 or AppKit path for that hook only.

**Tauri v2 is the fallback host**, not the starting point, and only as a sidecar: window URL is loopback HTTP, `tauri-plugin-updater` is not a dependency, Tauri commands do not call the engine. Choose it if the `tao` spike shows we would be reimplementing tray, autostart, and single-instance badly.

**Do not start with Electron.** Size, RAM, a second JavaScript runtime, and its updater are all cost, and none of them run `safe_off`.

**Do not start with a Swift app plus a separate WinUI app.** Swift is the right fallback for macOS terminate and Dock policy if `tao` cannot express them. WinUI 3 and MSIX stay out. A pure Win32 WebView2 window is the Windows fallback for session-end messages.

**Do not embed the engine in the shell.** Section 4.2.

The double-click entry points in `release.yml` change in Phase 1: `CFBundleExecutable` becomes the shell, and `Launch LaserCube Control.cmd` starts the shell. The CLI binary remains for USB, `pause`, probe, and walkthrough. Simulator double-click stays simulator-only, matching `docs/OPERATOR.md`.

### 5.2 Process and safety invariants (every phase)

These hold from the first shell commit onward. A phase that needs to weaken one is a rejected design, not a follow-up.

1. The process that holds the USB interface is the supervised child, and it can be killed by the supervisor without killing the process that then runs `safe_off`.
2. The shell never sends `SET_OUTPUT`, never links libusb, and never calls `/api/arm`.
3. The shell never `POST`s `/api/heartbeat`.
4. Start at login, reboot, crash restart, and "open the app" boot `Disarmed`, simulator mode, no `--allow-usb`.
5. Nothing in the shell restarts a supervisor that exited `70` or `99`. The operator does that by hand, after the E-stop path on `99`.
6. Hide, close, and minimize while the state is not `Disarmed` black out first and confirm `Disarmed` before the window disappears.
7. Quit, logoff, and shell crash all end in the supervisor shutdown path (stdin EOF after Phase 0), not in an orphaned `serve`.
8. `PAUSE.json` remains the only hardware lock. The shell does not touch the file.
9. The page stays the viewport-locked document in `src/ui/index.html`. The shell does not ship a second copy and does not inject CSS that creates a document scrollbar.
10. Physical keys, interlock, and E-stop stay mandatory. Exit `99` means the software could not prove the cube is dark.

### 5.3 Phase 0: engine ready for a parent that can die

No window yet. Changes are in the supervisor and its tests. The shell plan is blocked on this phase because of invariant 7.

Work:

- Supervisor treats EOF on its own stdin as operator shutdown: the same flag Ctrl+C sets in `run_supervised`. Child exit `75` during that flag stays `Ending::Shutdown` (already how `classify_exit` works once the flag is set). Leave `Report::exit_code` alone: `0` when the child exits by itself and no alarm fires, `70` when the ending was a fault or the child had to be killed (the `killed` flag forces `70` even on a Shutdown ending), `99` when the alarm fires. A Shutdown that had to kill a hung child stays exit `70` on the simulator and `99` if USB verify fails. Do not make every Shutdown return `0`.
- Stdin EOF and Ctrl+C both setting the flag is fine. The terminal workflow keeps working when stdin is a TTY that never hits EOF.
- A session-end switch (environment variable or a flag the shell will pass, documented, not a second safety policy) uses a short alarm: one banner write, no `ALARM_REPEATS` sleep loop, `safe_off` still required. Default Ctrl+C behavior keeps today's repeats so a human at a terminal can read them.
- On shutdown, persist a one-line result next to the log (`exit`, `safe_off` outcome, utc time) so the future shell can show it. Do not invent a new lock file.
- Do not change the child heartbeat line, the 1000 ms kill, the UI watchdog, or the bind address.

Acceptance, simulator, no hardware, in `cargo test`:

| Case | Expect |
|---|---|
| Parent closes supervisor stdin while the fake child is healthy | Child link closed, child exit observed, supervisor exit `0`, no `safe_off` USB open in simulator mode |
| Same, child ignores the closed link | Ending stays `Shutdown`, child is killed, simulator exit `70` because `killed` is set. USB mode (mocked) runs `safe_off` in order: open, `SET_OUTPUT(0)`, ring clear, `0x81`. Verify failure is exit `99` |
| Ctrl+C still shuts down when stdin is open | Existing `shutdown_closes_the_link_and_waits_for_the_child` behavior stays green |
| Session-end switch | Alarm written once, no multi-second repeat loop |
| Child already gone with status `0` | Exit `0`, and a missing cube does not raise PRESS E-STOP (existing test) |
| `--supervised` and `--supervisor-child` together | Still exit 2 |

Command-level check before Phase 1 starts: run `serve --supervised` on a spare port, `POST /api/arm` is unnecessary, kill the shell stand-in (a test parent), assert the supervisor's exit code and that nothing is still listening.

### 5.4 Phase 1: thin shell, both desktops

Spike first (throwaway log lines, can be deleted): a `tao` window on Windows and macOS that records session-end, quit, and window-close as three different events. Pass: logoff delivers `WM_ENDSESSION` or `applicationShouldTerminate`, Cmd+Q and the Quit menu take the terminate path, and the close button / Alt+F4 deliver a close the shell can treat as Hide without exiting. Fail: implement the missing hook in Win32 or AppKit and keep `wry` for the webview, or switch the host to Tauri v2 under the sidecar rules in section 5.1.

Then the shell:

- GUI binary beside the engine. Windows GUI subsystem. macOS bundle executable. Engine stays a console tool.
- Starts `serve --supervised` on `LASERCUBE_PORT` or 8765, OSC on the matching default. Waits until `/api/state` is `disarmed` and `allow_usb` is false, then shows the webview. If the port is taken by a process we did not spawn, do not spawn, do not kill on Quit, tray BLACKOUT still available.
- Tray / menu bar per section 1.4 and 2.4.
- Close versus Quit per section 1.6 and 2.6. macOS activation policy per section 2.5. `beginActivity` while the child is alive.
- Quit closes supervisor stdin and waits. Exit `99` is a native dialog whose text includes the PRESS E-STOP banner, and the shell does not spawn again by itself.
- WebView zoom locked, no document scrollbar at a short laptop height and at 1280 by 800. The internal log and cue panes may still scroll. That is the page's layout, not a shell bug.
- Double-click and the menu default: simulator only. USB session is an explicit dialog plus a full restart with `--allow-usb`, and it still boots `Disarmed`. Omit this menu item rather than ship a one-click USB connect if the dialog cannot be made obvious.
- Login opt-in off by default. When on: Startup-folder shortcut or `HKCU` Run on Windows, a per-user LaunchAgent or `SMAppService` login item on macOS with `KeepAlive` false. Command line never includes `--allow-usb`. No Task Scheduler restart, no `launchd` `KeepAlive`, no Windows Service.
- Logs: supervisor stderr to the existing log directory (`~/Library/Logs/LaserCubeControl` on macOS, beside the exe or under `%LOCALAPPDATA%` on Windows). The shell does not swallow the `99` banner.
- `release.yml`: the `.app` and the zip contain the shell, the ad-hoc deep signature still runs, the smoke test starts the engine the shell would start (simulator, spare port, `/api/state` disarmed, `allow_usb` false) and also checks that a parent dying closes the listener. Do not make the smoke test depend on clicking a tray icon in CI if the process test is solid. A manual pass on Mickey (window, hide, quit) is part of the phase.
- README / `docs/OPERATOR.md` install text updated in the same phase so double-click matches the new process. Terminal `--allow-usb` stays documented.

Acceptance:

| Case | Expect |
|---|---|
| Cold start | Window shows the console. `output_state=disarmed`, `allow_usb=false`. No USB device opened (simulator). |
| Page heartbeat | Webview network log or engine log shows `/api/heartbeat` from the page. Shell process does not send it. |
| Tray BLACKOUT while a test client has armed the simulator | State returns to `disarmed`. Soft blank is not the call that ran. |
| Close while disarmed | Process still listening. Tray still there. Dock icon may go away on macOS. |
| Close or minimize while armed (simulator) | Blackout happens before the window is hidden. State is `disarmed`. |
| Quit | Supervisor exit `0` in simulator. Port closed. No respawn. |
| Kill the shell (`TerminateProcess` / `kill -9`) | Supervisor observes EOF, exits `0` in simulator, port closed. This is the crash invariant. |
| Kill the engine child | Shell reports fault, exit `70` in simulator, does not relaunch. |
| Login-item style launch (shortcut with the default args) | Same as cold start. Process list shows no `--allow-usb`. |
| Second shell while the first holds the port | No second `serve`. Quit of the second leaves the first listening. |
| Playwright or `curl` against `127.0.0.1` during a shell session | `/api/state` works. Existing UI acceptance script still passes against the engine without going through the webview. |
| `lasercube-control pause status` and `probe-info` | Unchanged CLIs, not routed through the shell. |
| Viewport | No document-level scrollbar. BLACKOUT stays on screen at a short window height (the page's own rule). |
| Origin | A POST from the page to `/api/config` or `/api/arm` is not 403. A `file://` load is not used. |

Hardware is not an acceptance target of Phase 1. A USB session, if the menu exists, is tested only as far as "process started with `--allow-usb`, `/api/state` says disarmed, then we quit and the supervisor exits". Live light stays on the Gate 2 checklists.

### 5.5 Phase 2: signing, packages, badge

After Phase 1 is in daily use by Dave and Nick.

- Stay on T86 option A for as long as the operators are the known handful. Update the Open Anyway / Run anyway notes to name the shell.
- Check Smart App Control on Nick's PC before telling anyone the double-click is the supported Windows start. If enforcement is on, an unsigned GUI exe will not offer Run anyway, and the supported start remains the unblocked zip from `curl.exe` / `gh`.
- Add the shell artifacts to `SHA256SUMS.txt` so T189's minisign, when it lands, covers them. The shell does not verify, download, or restart.
- If the passive badge exists by then, the webview shows it because the page shows it. The shell adds no second check and no "Install update" button.
- Homebrew Cask and winget manifests are optional convenience pointing at the GitHub release. They do not change trust. Write them only if someone is actually installing that way.
- Paid signing, when Dave decides a stranger will download this in a browser: Developer ID Application, hardened runtime, notarize and staple the dmg, sign the shell and the engine. Then Azure Artifact Signing or SignPath for the Windows shell exe and the engine exe. Same publisher identity across versions so SmartScreen reputation can accumulate (T86). No EV, no Store, no Tauri updater "because we have a key now".

Acceptance: a clean machine following the README can open the simulator. A minisign-verified checksum file matches the zip and the dmg. No code path in the shell contacts the network except the loopback engine, plus the engine's own opt-in badge if the operator enabled it. An update attempt while `serve --supervised` is running is still refused by the T185 rules, outside the shell.

### 5.6 Phase 3: native niceties that do not move the safety boundary

Only after Phase 1's invariants have been lived with.

- Clearer tray icons and a Dock badge for armed versus laser on.
- A global blackout hotkey, as a convenience duplicate of the tray item, still implemented as `POST /api/blackout`. It does not replace the tray item (secure screens and focus can swallow hotkeys).
- "Open in browser" for the operator who wants a second view. The engine already allows a second client. Hiding the shell while that browser is what is keeping the heartbeat alive still follows the blackout-before-hide rule, so the operator is not depending on an invisible webview.
- Remember window frame, theme already lives in the page's `localStorage`.
- Still no in-process engine, no shell-side heartbeat, no login USB, no self-updater, no second `PAUSE.json`.

### 5.7 Explicit non-goals

- Live emission, Gate 2B, or any change to firmware behavior.
- Replacing OSC, Companion, or the Stream Deck path.
- A Windows Service, a `KeepAlive` agent, or any supervisor that relaunches the engine after exit `70` or `99`.
- Embedding WebView2's fixed runtime or Electron's Chromium "so the machine has no dependency".
- Editing `PAUSE.json` from the tray.
- A new HTTP API for arming from native code.

## Sources

- `docs/V1-ARCHITECTURE.md`
- `src/supervisor.rs`, `src/server.rs`, `src/main.rs`, `src/safety.rs`, `src/ui/index.html`
- `Cargo.toml`, `vendor/laser-dac/Cargo.toml` (`rusb` vendored on macOS and Windows)
- `.github/workflows/release.yml` (T84 launchers, ad-hoc `codesign`, smoke test)
- `docs/OPERATOR.md` (double-click is simulator-only)
- `docs/research/gen1-server-hang-keep-dark-watchdog.md` (T163: kill, then black out; OS restart does not darken the cube)
- `docs/research/v1-distribution-without-paid-signing.md` (T86)
- `docs/research/v1-packaged-app-updates.md` (T185, and T189 in `TASKS.md`)
- `docs/research/v1-5-audio-reactive-stack-and-latency.md` (ad-hoc signature and TCC prompts)
