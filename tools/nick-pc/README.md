# Nick's PC operator scripts (Gate 2, Windows)

PowerShell scripts used on Nick's PC for Gate 2 Checklist A/B with the LaserCube on USB.

- `gate2-checklist-b.ps1`: first-light walkthrough. `-Live` for the real run; without it, a keys-OFF dry run. `-AutoConfirm -PreviewLiveText` logs every LIVE pop-up text without showing any.
- `nick-ask.ps1`: one styled top-most pop-up (steel/amber/red border by state, YES vs NO / BLACKOUT, Esc = No). Launch it with a hidden window style: it spends the hidden flag on its console so nothing flashes.
- `nick-gate.ps1`: the "good time?" gate for anything that needs Nick's hands (see below).
- `nick-guide.ps1`: read-only "what you will see" window.
- `start-checklist-b.ps1`: single-use desktop Start button; works only while `start-button.armed` (UTC expiry) exists and deletes it on launch.
- `gate2-step4-6.ps1`, `gate2-step5-unplug.ps1`: Checklist A steps 4 to 6.
- `sfx/generate_pack.py` regenerates the 10 WAV cues; `sfx/play-sfx.ps1` plays one. The WAVs are not committed.

Paths are hard-coded for Nick's PC (C:\Users\nickt\...).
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



## Update Nick's PC in one command (update.ps1)

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\nickt\Code\lasercube-control\tools\nick-pc\update.ps1
```

| Step | What it does |
|---|---|
| Safety check | Refuses (exit 1, touches nothing) if any `--allow-usb` engine or walkthrough is running, any other lasercube-control process is open, or the engine on 8765 has USB allowed |
| Pull | `main` only, clean tracked files only, `git merge --ff-only origin/main` |
| Stop old simulator | `POST /api/blackout`, then stops the `serve` on 8765 (Windows locks the exe while it runs) |
| Build + test | `cargo build --release`, `cargo test` (logs in `logs\update-build.txt`, `logs\update-tests.txt`) |
| Restart | `target\release\lasercube-control.exe serve --port 8765 --osc-port 9000 --allow-host 100.123.118.113:8765`, hidden, logs in `logs\serve-8765-*.txt`; confirms `allow_usb=false` and DISARMED, otherwise blacks out and stops it |
| Summary | Commit, pull result, build, tests, simulator, and the hardware lock (`lasercube-control pause status`: local `PAUSE.json` and `origin/main`) |

It never arms, never sends anything but `/api/blackout`, and never passes `--allow-usb`. If the build or tests fail, the simulator still comes back (on the old binary if the build failed) and the script exits 1 naming the step. Options: `-SkipTests`, `-NoRestart`, `-Port`, `-OscPort`, `-AllowHost`. It does not change the logon autostart item.
