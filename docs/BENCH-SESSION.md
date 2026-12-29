# Bench session: one sitting at the cube

The sheet for the person who runs the PC during the one bundled hands-on session (TASKS T250, T255 and T262). Nick does the hands-on steps from the pop-ups. The software does the rest and checks it with the camera.

| | |
|---|---|
| Status | Written and rehearsed in the simulator. Not run on the real cube |
| Needs first | Dave's go for this session, and Nick at the cube |
| Time | About 20 minutes for the run, plus the crash tests in part 3 |
| Pop-ups | 11, plus a GREEN button pop-up only if the cube goes dark by itself |
| Step file | [`bench-session.json`](../tools/walkthrough/bench-session.json) |

> **Class 4 laser.** Glasses rated OD4+ for 445, 520 and 635 nm on everyone in the room. Nick keeps a hand on the E-stop while the keys are ON. The E-stop and keys are the stop that counts; software is a backup.

## What Nick does

| # | Pop-up | Keys | Light |
|---|---|---|---|
| 1 | Check the setup: aim, camera, glasses and phone ready | OFF | No |
| 2 | Pull the USB cable, count to ten, push it back in | OFF | No |
| 3 | Glasses on, keys ON, E-stop OUT, white light flashes twice, GREEN once | ON | Next |
| 4 | Press the E-stop on the bass hit | ON | Yes |
| 5 | Did the light go out at once? | ON | No |
| 6 | E-stop OUT, white light flashes twice, GREEN once | ON | Next |
| 7 | Photograph the test picture, the circle and each clip, straight on | ON | Yes |
| 8 | Stand by the E-stop during the crash tests | ON | Yes |
| 9 | E-stop IN, keys OFF | OFF | No |
| 10 | Cube power off, tell Dave about the smart plug, send the photos | OFF | No |
| 11 | Done | OFF | No |

NO on any pop-up blacks out and ends the run.

## What each part proves

| Part | Task | Pass |
|---|---|---|
| Checklist A | 0.9 exit gate | Connects DISARMED with output read back as 0; disarm, watchdog and USB unplug all end DISARMED |
| Burn scan rates | T192 | The cube reads back 2, 3, 5 and 15 kpps, then 25 again after a stop, a disarm, a Blackout and a finished job |
| Camera box | T70 | DARK with the laser off, LIGHT on the first lit step after it |
| **E-stop with light on** | 0.9 exit gate | Camera goes LIGHT to DARK at the press while the software still says LASER ON |
| Brightness 50% down to 10% | 0.9 exit gate | A frame at each step. At the low end trust the frame, not the camera verdict |
| Stops | T76, T63, T65 | Watchdog within 1.5 s three times; the live panel clears within 200 ms of four Blackouts |
| Framing outline | T76, T64 | Outline visible at 10% and at 50% dimmer |
| RGB Bars | T230 | Samples a second and free buffer slots in the same range as the grid and the circle |
| Drawing logo | T209 | The logo draws itself on the wall |
| Circle | T262 | Width and height of the circle match in the straight-on photos |
| Converted clips | T255 | Each clip is recognisable on the wall |
| Fan windows | T57 | Five 20 second marks to line up with the microphone recording |
| Crash tests | T162, T174 | Part 3 below |

## 1. Before Nick arrives

1. Update the checkout on the PC the cube is plugged into, then build:
   ```powershell
   git pull
   cargo build --release
   ```
2. Check that the hardware is unlocked:
   ```powershell
   .\target\release\lasercube-control.exe pause status
   ```
3. Put the clips in one folder, for example `C:\bench-clips`. They play in name order, 20 seconds each. Put the FREQ clip first by naming it `01 FREQ.llvclip`. Keep clips out of the repository.
4. Start the webcam stream and open `http://127.0.0.1:8770/stream` to check it.
5. Choose the camera box with the laser off (T70). From `tools\camwatch`, with your own numbers for the wall area where the beam lands:
   ```powershell
   python camwatch.py --relearn --frame-size 1280x720 --watch "target=X,Y,W,H"
   ```
   Leave it running. Write the four numbers into the T70 row.
6. Close every other Laser Live window and server, so the cube is free.
7. Rehearse without the cube:
   ```powershell
   .\target\release\lasercube-control.exe walkthrough run tools\walkthrough\bench-session.json --auto-confirm --clips C:\bench-clips
   ```
   It has to end with `SESSION DONE`.
8. Start a microphone recording and a wall video before the cube gets power, and write down the UTC start time of both. Ten minutes of fan noise after power on is part of T57.

## 2. The run

Start this when Dave has said go and Nick is at the cube:

```powershell
.\target\release\lasercube-control.exe walkthrough run tools\walkthrough\bench-session.json --live --hardware --clips C:\bench-clips --camwatch-log tools\camwatch\out\camwatch.jsonl --camera-script tools\walkthrough\camera-check.ps1
```

- Without camwatch, use `--cam-url http://127.0.0.1:8770/stream` in place of `--camwatch-log`. That detector sees green only.
- `Ctrl+C` blacks out and stops the run.
- If the run stops early, fix the cause and start again. There is no way to resume in the middle.

## 3. Crash tests by hand

The run stops its server and shows Nick pop-up 8. The keys are still ON. Stay in contact with Nick. **If a still, bright dot stays on the wall, Nick presses the E-stop.**

For each test, open `http://127.0.0.1:8766`, set the dimmer to 10%, fire **RGB Circle**, then press **ARM** and **LASER ON**. Note the UTC time of each crash. The circle is lit all the way round, so the last point sent before a crash is a lit one.

Get the process ids after **LASER ON**, in a second PowerShell window. Kill by id only: the walkthrough itself is also a `lasercube-control.exe`, and it has to stay open.

```powershell
$server = (Get-NetTCPConnection -LocalPort 8766 -State Listen).OwningProcess
$supervisor = (Get-CimInstance Win32_Process -Filter "ProcessId=$server").ParentProcessId   # tests B and C only
```

| Test | Start | Crash it | Write down |
|---|---|---|---|
| A. Host stops (T162) | `.\target\release\lasercube-control.exe serve --allow-usb --port 8766` | `Stop-Process -Force -Id $server` | What the wall shows for 10 seconds: dark, the circle, or one dot. Then run `probe-info` and note the free ring buffer |
| B. Server hangs (T174) | The same with `--supervised` | `pssuspend $server` (Sysinternals) | Time to dark, the supervisor's `GET_OUTPUT` line and its exit code: 70 is good, 99 means press the E-stop |
| C. Supervisor dies (T174) | The same with `--supervised` | `Stop-Process -Force -Id $supervisor` | Time to dark. The server should black out by itself and exit |

After each test start the next server. It sends output off when it connects. Note whether the cube lights again without GREEN. End with the last server stopped by `Ctrl+C`.

Then two fan checks for T57, laser off, 20 seconds each. Note the UTC times:

```powershell
$cube = Get-PnpDevice | Where-Object InstanceId -like 'USB\VID_1FC9&PID_04D8*'
$cube | Disable-PnpDevice -Confirm:$false
# listen for 20 seconds
$cube | Enable-PnpDevice -Confirm:$false
```

For the second, open the cube in Device Manager. If it has a **Power Management** tab, allow the computer to turn the device off, listen, then put it back. If there is no tab, write "not offered". PowerShell has to run as administrator for both.

Run `probe-info` once to confirm the cube is back, then tell Nick to click DONE.

## 4. After the run

1. Stop the microphone recording, the wall video and camwatch.
2. Open `report.md` in the evidence folder that the run printed.
3. Copy the report, the timeline and the frames that prove each line to `docs/verification/DATE-nick-session/`. Leave clips and people's faces out: the repository is public.
4. For the E-stop, match the wall video to the `E-STOP CUE` line by UTC. The `E-STOP CUT` line is later than the real cut, because it includes Nick's reaction and the camera's delay.
5. Measure the circle's width and height in the straight-on photos.
6. Write each result into its row in `TASKS.md`.
7. The run does not lock the hardware. Whether to lock it afterwards is Dave's decision.
