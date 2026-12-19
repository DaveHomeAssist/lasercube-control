# Nick's computers: operator scripts (Gate 2, Windows)

PowerShell scripts used on Nick's Windows computers with the LaserCube on USB. Nick has two, and the cube can be on either one:

| Machine | What it is | Tailscale (`nononsensephl`) | LaserCube software | Notes |
|---|---|---|---|---|
| `DESKTOP-OAURU90` | Nick's desktop PC | `100.123.118.113` | Source checkout at `C:\Users\nickt\Code\lasercube-control`, built with cargo | Gate 2A/2B and first light (2026-12-17). Port-forward `100.123.118.113:8765 -> 127.0.0.1:8765` for simulator viewing. |
| `illixir` | Nick's Lenovo 82H8 laptop, Windows 11 Pro | `100.110.94.100` | Packaged installer (Laser Live `v0.9.0-test.2`); hardware engine started by the `LaserCubeHW` / `LaserCubeUI` scheduled tasks | Live test 2026-12-18 (`docs/verification/illixir-12-18/`). Lock folder `C:\Users\nickt\LaserCube-lock\`. SSH `nickt@100.110.94.100` (key only); the firewall only opens port 22 to the tailnet, so view 8765/8766 through an SSH port-forward. |

Both use the Windows account `nickt`, so the `C:\Users\nickt\...` paths below are the same on each. Before running anything, confirm which machine the cube is plugged into.

- `gate2-checklist-b.ps1`: first-light walkthrough. `-Live` for the real run; without it, a keys-OFF dry run. `-AutoConfirm -PreviewLiveText` logs every LIVE pop-up text without showing any.
- `nick-ask.ps1`: one styled top-most pop-up (steel/amber/red border by state, YES vs NO / BLACKOUT, Esc = No). Launch it with a hidden window style: it spends the hidden flag on its console so nothing flashes.
- `nick-gate.ps1`: the "good time?" gate for anything that needs Nick's hands (see below).
- `nick-guide.ps1`: read-only "what you will see" window.
- `start-checklist-b.ps1`: single-use desktop Start button; works only while `start-button.armed` (UTC expiry) exists and deletes it on launch.
- `gate2-step4-6.ps1`, `gate2-step5-unplug.ps1`: Checklist A steps 4 to 6.
- `sfx/generate_pack.py` regenerates the 10 WAV cues; `sfx/play-sfx.ps1` plays one. The WAVs are not committed.

Paths are hard-coded to `C:\Users\nickt\...` (same on both machines). The Gate 2 scripts expect the source checkout at `C:\Users\nickt\Code\lasercube-control`, which is on DESKTOP-OAURU90; on illixir, check the checkout exists first.
Status: the no-flash pop-up (this nick-ask.ps1 + hidden Start-Process in the runner) is not yet tested on hardware; it is swapped in on Nick's PC only after live run 5 ends.
nick-gate.ps1 was written on a Mac and has not run on Windows yet: run its `-SnapshotPng` test on Nick's PC first.

## Asking Nick for hands-on steps: nick-gate.ps1

Ask Nick only for physical necessities: power, cables, keys, E-stop, camera placement. Collect everything you need from him into one list and make one `nick-gate.ps1` call for it, not a string of pop-ups.

What Nick sees:

1. "Is now a good time?" with **Yes, now** / **Snooze 5 min** / **Snooze 30 min**. A snooze hides the pop-up and asks again after that delay, until he says Yes. Closing the window or Esc = Snooze 5 min, never Yes. The sound (`-Cue`, default `riser_wobble`, `-Cue none` for silence) plays on this first pop-up only.
2. One pop-up listing every step, with **Done** and **Not now (ask in 30 min)**. Not now waits 30 min, then starts again at 1. Closing it or Esc = Snooze 5 min, then 1 again.

Every button has the same neutral colour, and focus starts on a snooze button, so a stray Enter never answers Yes or Done. Nothing is red: red is only for a real stop, like nick-ask's NO / BLACKOUT. Keep each step one short physical action ("Turn both keys ON", "Pull the E-stop OUT" "Press the GREEN button ONCE after the white light flashes twice").

It runs until Nick clicks Done, which can take hours, so run it as a background command and read the answer file when the process exits (or poll for the file). Launch it hidden, like nick-ask. From PowerShell:

```powershell
powershell -NoProfile -STA -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\Users\nickt\Code\lasercube-control\tools\nick-pc\nick-gate.ps1 -Title 'LaserCube' -Steps 'Turn both keys ON','Pull the E-stop OUT','Press the GREEN button ONCE after the white light flashes twice' -AnsFile C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\nick-gate\ans.txt
```

From Git Bash or cmd, give each step as its own double-quoted argument (bash turns `'A','B'` into the single step "A,B"), or join them with `|` in one argument:

```bash
powershell -NoProfile -STA -ExecutionPolicy Bypass -WindowStyle Hidden -File 'C:\Users\nickt\Code\lasercube-control\tools\nick-pc\nick-gate.ps1' -Steps "Turn both keys ON" "Pull the E-stop OUT" "Press the GREEN button ONCE after the white light flashes twice" -AnsFile 'C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\nick-gate\ans.txt'
```

Or write one step per line to a file and pass `-StepsFile` instead of `-Steps`. A script that polls (like the runner) should use `Start-Process powershell.exe -WindowStyle Hidden -ArgumentList ...` with each spaced value wrapped in `"` quotes, as the runner does for nick-ask. Don't call `powershell -WindowStyle Hidden` directly from a console you can see: it hides that console.

The script deletes any old answer file at start and writes the new one in one go at the end:

```
Done
started  2026-12-17 08:30:05 -08:00
snoozed  2026-12-17 08:30:40 -08:00  5 min  Snooze 5 min button
snoozed  2026-12-17 08:36:02 -08:00  30 min  Not now on the steps pop-up
yes-now  2026-12-17 09:06:11 -08:00
done     2026-12-17 09:08:30 -08:00
```

The first line is `Done`, or `Error: ...` (exit code 1) if it could not run. Each event is also appended to a log next to the answer file: same name, `.log` extension (`-LogFile` to change it). To withdraw the request, stop the process; it writes no answer.

Testing: `-SnapshotPng C:\temp\gate.png` writes `gate-1-gate.png`, `gate-2-gate-again.png` and `gate-3-steps.png` without waiting or playing a sound, then exits. `-FastSnoozeForTest` turns the 5 and 30 min snoozes into 5 and 30 seconds.



## Update a source checkout in one command (update.ps1)

Works on either machine that has the source checkout and a Rust toolchain. On illixir, which runs the packaged build, update by installing the newer `laser-live-windows-x64-setup.exe` release instead, unless a source checkout has been set up there.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\nickt\Code\lasercube-control\tools\nick-pc\update.ps1
```

| Step | What it does |
|---|---|
| Safety check | Refuses (exit 1, touches nothing) if any `--allow-usb` engine or walkthrough is running, any other lasercube-control process is open, or the engine on 8765 has USB allowed |
| Pull | `main` only, clean tracked files only, `git merge --ff-only origin/main` |
| Stop old simulator | `POST /api/blackout`, then stops the `serve` on 8765 (Windows locks the exe while it runs) |
| Build + test | `cargo build --release`, `cargo test` (logs in `logs\update-build.txt`, `logs\update-tests.txt`) |
| Restart | `target\release\lasercube-control.exe serve --port 8765 --osc-port 9000 --allow-host <this machine's tailnet IP>:8765`, hidden, logs in `logs\serve-8765-*.txt`; confirms `allow_usb=false` and DISARMED, otherwise blacks out and stops it |
| Summary | Machine, commit, pull result, build, tests, simulator, and the hardware lock (`lasercube-control pause status`: local `PAUSE.json` and `origin/main`) |

It never arms, never sends anything but `/api/blackout`, and never passes `--allow-usb`. If the build or tests fail, the simulator still comes back (on the old binary if the build failed) and the script exits 1 naming the step. Options: `-SkipTests`, `-NoRestart`, `-Port`, `-OscPort`, `-AllowHost`. It does not change the logon autostart item.

The default `-AllowHost` comes from `$env:COMPUTERNAME`: `DESKTOP-OAURU90` gives `100.123.118.113:<port>` and `ILLIXIR` gives `100.110.94.100:<port>`. On any other machine the simulator answers on `127.0.0.1` / `localhost` only, unless you pass `-AllowHost`. Pass `-AllowHost ''` to turn it off on a known machine. Add a new computer to `$KnownHosts` at the top of `update.ps1`.
