# LaserCube Control Operator Manual (v1.0)

Operator guide for `lasercube-control`, driving the **Wicked Lasers / X-Laser LaserCube 1.2W (Gen 1 USB)** (`VID:PID 0x1fc9:0x04d8`, Firmware 3.7).

> **Class 4 laser.** Everyone in the room wears OD4+ laser safety eyewear covering 445 nm (blue), 520 nm (green), and 635 nm (red). Keep the beam aimed at a matte wall or beam dump with no reflective surfaces in the path, keep people out of the projection zone, and keep a hand on the physical E-stop whenever keys are ON. Software blackout is a backup, never the only safety stop.

## 1. Install

Prebuilt **unsigned** packages of **Laser Live**, the native app, are published on the [GitHub Releases](https://github.com/DaveHomeAssist/lasercube-control/releases) page on every `v*` tag, and as workflow artifacts from the `Native apps` workflow on every push. Laser Live opens the console in its own window with a tray / menu-bar icon; no browser is needed. Details: [docs/NATIVE-APPS.md](NATIVE-APPS.md).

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

## 2. Simulator Quick Check

Run these commands from the repository root on any machine (zero hardware required; uses spare ports `8799` / `9799` so show ports `8765` / `8766` / `9000` stay free):

```bash
# Start the offline simulator
cargo run -- serve --port 8799 --osc-port 9799
```

In a second terminal while the simulator is running:

```bash
# Inspect state and live telemetry
curl -s http://127.0.0.1:8799/api/state | head -c 300
curl -s http://127.0.0.1:8799/api/live

# Validate and inspect a guided walkthrough step file (dry run)
cargo run -- walkthrough validate tools/walkthrough/checklist-b-first-light.json
cargo run -- walkthrough plan tools/walkthrough/checklist-b-first-light.json | head -n 20
```

Open `http://127.0.0.1:8799`. The console boots **DISARMED** at 10% brightness. Click **1. ARM**, then **2. LASER ON**, pick a cue, and test **BLACKOUT** (`Space` or `Esc`).

### Video studio (movies to laser clips)

1. Open **Clips** and press **Video**, then **Choose a movie**. Or drop a movie anywhere on the console. MP4 (H.264) works everywhere.
2. The first 10 seconds are read and drawn by themselves. To use another part, drag the green box on the film strip, pull its ends, or type **Start** and **Length** (up to 30 s).
3. Pick a look. **Outline** suits faces, logos and animation. **Shape** suits a bright subject on a dark background. **Moving** suits people or cars filmed with a fixed camera.
4. If lines are missing, raise **Sensitivity**. If the picture is messy, lower it or raise **Drop small bits**. **Auto** starts over.
5. Press **Add to Clips**, then **Put on a pad** and press the pad.
6. To use the clip in another laser program, pick **ILDA (.ild)** under **File type**, press **Export** and choose where the file goes. An `.ild` holds no frame rate, so set the same rate in the other program. **Laser Live clip (.llvclip)** keeps everything and is for another copy of Laser Live.

While the save window is open, Space and Esc go to that window. On Windows the Blackout button in Laser Live still works; on a Mac close the window first, or use **Disarm** in the menu bar.

The studio never arms or changes the output. Arm, Laser on and Blackout stay on screen, and while the laser is on the live output shows in the corner. Details: [Video studio v1](specs/video-studio-v1.md).

### Text clips (words to laser clips)

1. In the **Clips** tab press **Text** and type. Enter starts a new line; up to four lines and 120 characters.
2. Pick letters, motion, colour and size. The preview is what the pad will play. **One pass** is the time of one run of the motion; it follows the length of the text until you move it.
3. **Put on a pad…** saves the clip and lets you press the pad for it. **Add to Clips** only saves it.
4. To change it later, select it in Clips and press **Edit**. **Save** changes that clip on every pad that holds it, and a show file keeps working with it. **Save as new** leaves the first one alone.

If the clip is playing while you save, the output stays as it is until you fire its pad again. Long text flickers when it is all shown at once; the editor says so, and **Scroll** or **Words** solves it. Space types a space in the text field, so use **Esc** or the button for Blackout there.

### SVG motion (drawings that move)

1. In the **Clips** tab press **Add**, then **Animate an SVG**, and choose the file. Or select an SVG in Clips and press **Animate**. If the SVG has animation of its own, that plays; a still drawing starts with **Draw on**.
2. Pick a **New track** and press **Add track**. A track changes everything, or one shape if that shape has an id in the SVG. Untick a shape to leave it out.
3. Drag the diamonds on the timeline to change when things happen. **Draw on**, **Draw off** and **Trace** have a start and an end. **Move, turn, scale**, **Fade** and **Color** have keys: select one to set its size, turn, position, brightness or color, and press **Add at playhead** for another. **Show and hide** has parts instead of keys, added the same way.
4. **P** plays and pauses, **[** and **]** step one frame. Space and Esc are Blackout everywhere in the editor, the name field included.
5. **Preview: Through output filter** shows the frames with your zones, geometry and dimmer applied. **Source** shows the drawing alone. The dashed frame is the edge of the preview.
6. **Put on a pad…** saves the clip and lets you press the pad for it. **Add to Clips** only saves it. A changed motion is saved as a new clip, so pads keep the one they have.

The editor warns about frames that hold the beam still. Those spots go dark when the clip plays, so add movement or make the shape larger.

Nothing in the editor changes the output. More points in a frame means fewer redraws a second and more flicker; the readout above the timeline shows both.

### Show timeline: zoom, drag, GO and BACK

- **+** and **−** zoom the strip around the playhead, **Fit** shows all of it. Turn the wheel over a zoomed strip to move along.
- Drag an entry to change its start. It is written at once, unless the table has edits you did not save: then press **Save entries** for all of them. Not in Blind.
- **MIDI:** Setup > MIDI has tiles for Timeline GO and Timeline BACK. Press Learn, then the button on your controller.
- **DMX:** channel 16. Send 15 for GO and 25 for BACK from a button, and 0 between presses. A fader passes through GO on its way to BACK.

GO and BACK never arm and never turn the laser on. If the laser is on, they change what it draws.

### Effect rack (Effects tab)

Up to eight effects on a cue, drawn from top to bottom: **Rotate**, **Pulse**, **Wave**, **Mirror** and **Color cycle**.

- **Which cue:** the rack shows the cue that is active. To set up another one, open its pad's menu (right click, or press and hold) and choose **Edit effects…**. That does not fire the pad. **Follow live** goes back to the active cue.
- **Knobs:** drag up or down, with Shift for fine steps. Arrow keys take small steps, Page Up and Page Down large ones. Double click for the default. Click the number to type a value; speeds go from -10 to 10. The mouse wheel only scrolls.
- **On / Off** keeps an effect's settings. Drag the grip or press the arrows to change the order. **Clear** removes all of them, and turns into **Undo** until the next change.
- **When it shows:** on the active cue, at once. On another pad, when it fires. In Blind, after **Apply to Live**.
- **"Not drawn: this would pass 1,250 points"** on a mirror means the picture would flicker, so the mirror was left out. Switch another mirror off to make room. It does not show in Blind or for a cue that is not live.
- **It never arms, turns the laser on or fires a cue.** Dimmer, zones and masks still apply after the effects. Space and Esc black out in the middle of a drag.
- **Rotate here and in Geometry add up.** This one spins one cue. Geometry turns the whole output to a set angle.
- **Older versions of Laser Live** draw an effect that is off as if it were on. Remove it before you take a show to one.

### Media library (Clips tab)

- **Two tabs.** **Scanner** holds content made for a laser: `.ild`, `.svg`, sequences, text and the built-in patterns. **Images & video** holds content traced from pictures.
- **Add** has five choices. **Import files** takes `.ild`, `.svg`, `.llvclip`, `.preview` and images (PNG, JPG, GIF, WebP); a movie opens the Video studio. **Import folder** takes everything usable in a folder and the folders inside it, up to 500 files, and says how many files it left out. **Convert a movie** opens the Video studio. **Write text** opens the text editor. **Animate an SVG** opens the motion editor. **SVG framing**, below them, sets whether an imported drawing is fitted by its artwork or by its page.
- **Drop files or folders** anywhere on the console. Numbered laser files in one folder come in as one sequence. Importing never changes a pad or the output. The library stays between runs, in a per-user folder or the one given with `--media-dir`.
- **Images** are traced by their outlines, in the image's own hues at full drive. A GIF gives its first picture. An image with no clear edges is refused.
- **Panels** go where you want them. Drag a tab onto another panel to join it, to an edge to sit beside it, or out of the window for its own window. Each panel's **...** button does the same without a drag. **Layout** (top right) holds four ready layouts and your own, brings back a hidden panel, undoes the last change, and locks the panels for a show. Arranging panels never changes the output, and Arm, Laser on, Disarm and Blackout stay in the main window.
- **Browse** opens the library large, over the preview and timeline. A tile moves while the pointer is on it. Drag a tile to a pad, or select it and press Assign. Blackout, Arm and the pads stay where they are, and the live picture shows in the corner while the laser is on.
- **Find:** type in the search field or press a kind. Space is Blackout in the search field, so search ignores spaces in names.
- **Assign to pad:** select an item, press **Assign to pad**, then press a pad. Or press an empty **+** pad and choose the item for it. The output does not change. If the pad is the one playing, it reads "Next fire: name" until you fire it.
- **Take off pad:** select the item and press **Take off pad** with the pad's number. The pad is blank from its next fire, and what is on air does not change.
- **Assigning replaces the pad's pattern.** To get a built-in pattern back, assign it from the Scanner tab, kind **Built-in**. The pad takes the pattern's name. Pad 10, the Clip Player, does not take patterns.
- **Play** puts the item on pad 10 and fires that pad. **Stop** fires the Blank pad.
- **Rate and Playback** belong to the item and act at once on every pad that holds it, also while it plays. In Blind they are staged.
- **Delete** is refused while a pad uses the item.
- **Missing media:** a show from another machine loads even if it names items this library lacks. Those pads read "Missing: name" and play blank.
- The preview shows the source, before zones, dimmer and guards. The Live view shows the output.
- **Safety:** clips go through the same dimmer, zones and guards as the built-in patterns. Details: [Safety layer](SAFETY-AND-WORKFLOW.md#media-and-motion-use-the-same-filter).

### Console modes: Live, Forge and Blind

The header holds a **LIVE / FORGE** switch and a **BLIND** key. Each mode has its own colour on the header band, the brand name and the view label, and is always named in text too. The frame around the view shows the laser state on its own: amber for ARMED, red for LASER ON. Red stays reserved for LASER ON and BLACKOUT.

- **Live (teal), "Laser Live":** shows, cues and clips.
- **Forge (violet), "Laser Forge":** Burn / Engrave.
- **Switching Live and Forge always blacks out and disarms.** While the laser is on, the console asks first.
- **Changing DMX or MIDI while the laser is on** asks first when the output would go dark or get brighter. If the light or the level changes before you answer, nothing is changed and it asks again with the new level.
- **Blind (striped orchid):** like the Eos Blind key. Cue, pattern, PPS, clip and Forge settings you change are staged, and nothing staged reaches the DAC. The live show keeps running, and OSC, MIDI, DMX, timecode and audio still drive it. Dimmer, zones, flips, colour balance, BLACKOUT, disarm and the hardware lock always act live. Forge framing or start, and loading a show file, are refused while Blind is on.
- **Blind views:** the main view draws the staged look, labelled "Blind preview · not sent to laser". An inset draws the live output from the frame the engine handed the DAC, and stays dark unless LASER ON.
- **Leaving Blind:** **Apply to Live** (asks first while lit) or **Discard**. Neither one ever arms. Blind stays on across a Live/Forge switch, and BLACKOUT does not leave it.

API: `POST /api/blind` with `{"action":"enter"|"apply"|"discard"}`. `/api/state` carries `blind` (the staged copy and its edit count) and `blind_preview`. `preview` is always the frame that was sent.

## 3. Hardware Arming Order

Nothing emits light until both the physical interlock and the software two-step are satisfied. Follow this order every time:

1. **Power and USB:** Seat the DC power cable firmly at the cube, then connect Micro-USB.
2. **Room check:** OD4+ eyewear on, reflective objects cleared, people out of the beam path, hand near the E-stop.
3. **Keys ON:** Turn both keys ON. After any power-up, cycle OFF then ON.
4. **E-stop OUT:** Release the red STOP button.
5. **White light flashes twice:** Wait for the E-stop box's white indicator light to flash twice.
6. **Press GREEN once:** Press and release the **GREEN RESET** button once. Do not hold it or press it rapidly. If the cube is still dark after ~10 s, press GREEN once more.
7. **Start server with `--allow-usb`:** Connect USB in the console. The engine always opens in **DISARMED** state, sends `SET_OUTPUT(0)`, and verifies `CMD_GET_OUTPUT (0x81) == 0` before proceeding (FW 3.7 boots at `output_enabled = 1`).
8. **Software two-step:** Click **1. ARM**, then **2. LASER ON**. Start at 10% brightness on a moving pattern (such as Cue 1 Test Grid).
9. **Stop:** Press **BLACKOUT** (`Space` or `Esc` in the console, or OSC `/lasercube/blackout`) for a hard `SET_OUTPUT(0)` stop. The laser goes off and the console **stays ARMED**: **LASER ON** relights it. Press **DISARM** (button, OSC `/lasercube/disarm`) to also disarm; then the console needs **ARM**, then **LASER ON**. Use **Blank** (`POST /api/blank`) for a soft blank between cues/stages (also stays ARMED). Always press **DISARM**, then the red E-stop, and turn keys OFF when finished.

## 4. What Re-lights Without GREEN (Verified T6 Findings)

Hardware testing on 2026-12-17 (T6 Run 2, verified on camera) established which events re-latch the US E-stop box and which do not. Rows marked *manual* come from the Wicked Lasers manual and LASERBOT's T43 note and were not re-tested on 12-17:

| Event | Needs GREEN again? | Notes |
| --- | --- | --- |
| Main DC power loss or loose DC jack (*manual*) | **Yes** | Cycle keys OFF -> ON, E-stop OUT, wait for 2 white flashes, press GREEN once. |
| Red E-stop pressed or E-stop cable disconnected | **Yes** | Release E-stop, wait for 2 white flashes, press GREEN once. |
| Key switch turned OFF (*manual*) | **Yes** | Turn keys ON, wait for 2 white flashes, press GREEN once. |
| Server restart / reconnect | **No** | Re-arms via software `ARM -> LASER ON` without pressing GREEN. |
| Idle stream / empty ring buffer | **No** | Resumes lighting as soon as lit samples resume. |
| Software `SET_OUTPUT(0)` -> `SET_OUTPUT(1)` (BLACKOUT, watchdog) | **No** | Re-arms via software `ARM -> LASER ON` without pressing GREEN. |
| Micro-USB unplug and replug (DC power + interlock undisturbed) | **No** | Reconnect in DISARMED state, then `ARM -> LASER ON` re-lights without GREEN. |

**Important:** USB cannot read the hardware E-stop latch (`0x81` only reports the software output flag). If the Live strip says `Sending light, cube consuming` while the target is dark, trust the camera or your eyes and repeat the hardware arming order (steps 3 to 6).

## 5. Safety Zones, Keep-Out Masks, and Output Limits

Every frame passes through the deterministic `SafetyFilter` before reaching USB or the simulator preview:

- **Keep-in zone (`x_min..=x_max`, `y_min..=y_max`):** Default `-0.5..=0.5`. Points outside the box (including below the `y_min` horizon floor) are clamped and blanked (`RGB 0,0,0`).
- **Keep-out masks:** Arbitrary blanking rectangles added, edited, or removed in the console Safety panel (for example, to blank out a camera lens, door, or reflective fixture). Any point inside a keep-out rectangle is forced to black.
- **Geometry and keystone:** X/Y flip, scale, rotation, offset, and optional corner-pin keystone (`safety.keystone`) run before the keep-in and keep-out checks, so safety zones always bound the final warped beam.
- **Bow and wide angle:** three sliders at the bottom of Geometry, all 0 (off) at the start. They straighten a picture whose edges curve, and act at once, like keystone.
  - **Bow X** bends the left and right sides and **Bow Y** the top and bottom, from -25% to 25%. Minus pulls the corners in, plus pushes them out.
  - **Wide angle**, 0 to 35°, is for a wide picture on a flat wall. Set it to half the scan angle, about 20 to 25°, then trim with Bow.
  - **Reset bow and angle** sets all three to 0. Press it again to undo.
  - Like keystone they run before the zones, so a keep-out mask keeps covering the same place. Between two points far apart the beam still runs straight, and that straight line is what the mask check tests. The blue dashed keystone outline is drawn without them.
  - Simulator only: not tried on the cube. Which mirror comes first there is not checked, so Wide angle may bend the wrong pair of sides. Check with a square at low level first.
- **Size:** the **Size** slider in Geometry scales width and height together (10 to 150%) and keeps their ratio. Use the X and Y boxes only to trim one side. **Move** on the preview (or **M**) lets you drag the picture into place and scroll to size it; the position pad in Geometry does the same from the panel. Size applies to every cue, built-in shapes too, and changes live output at once. **Edges cut by the safety zone** on the preview means part of the picture is outside the keep-in zone: lower Size or change Offset.
- **Rotate:** the **Rotate** slider in Geometry turns the picture around its own middle, live and for every cue. Drag right to turn right; it stops at each quarter turn. Type an exact angle in the **°** box under the X and Y boxes, where plus is left. With **Move** on, the two arrow buttons turn 15° a press. **Reset geometry** takes the turn out too. Corners that turn past the keep-in zone are blanked.
- **Armed reminder:** Blackout leaves the laser armed. While it is armed with the laser off, the time counts next to **Armed** at the top. After 5 minutes a note offers **Disarm** or **Keep armed**; Keep armed puts it away for another 5 minutes. It never disarms by itself and never blocks a control.
- **Master dimmer:** `0%` to `100%` (boots at `10%`).
- **Cue keys:** turn on **View, Cue keys** to fire pads 1 to 12 with `1 2 3 4`, `Q W E R` and `A S D F`, and the timeline's GO with `G`. Each pad shows its key. It is off every time the app starts. No key arms or turns the laser on. Press `?` for every shortcut.
- **Color balance presets:** Per-channel `min` (`0.0-0.20`), `max` (`0.0-1.0`), and `gamma` (`0.20-4.0`) apply only to lit points; blanked points always stay `0`. The master dimmer always wins: no channel leaves above the dimmer, even with a `min` floor (a 20% floor at a 10% dimmer outputs 10%). The neutral "Colour floor ... capped by dimmer" note under the dimmer shows while any floor is above 0.
- **Scan-rate cap:** Clamped to `<= 25,000` PPS by default for Gen 1 AT-25K scanners.
- **Static-beam / dwell guard:** Show mode blanks any beam dwelling within `0.015` normalized radius for more than `10 ms` (flickering lit/blank on one spot, or dark trips away from it, still count as one dwell until there is light somewhere else, so a tiny shape alone in the picture goes dark). Running Burn jobs use a stall guard scaled to `1.5x` planned travel time. A beam that alternates between 2 or 3 spots (with or without blanked jumps between them) is blanked after the same limit by the hot-spot guard (T139); it counts in the same dwell counter.
- **Path optimizer:** off by default. Turn it on in **Setup, Diagnostics, Scanner path**. It makes the mirrors' steps smaller and adds short holds at corners and line ends before the safety checks, so shapes may look sharper and jumps cleaner. It changes live output at once and is saved in the show file.
  - **The numbers are inferred, not measured on the cube** (T187 does that). Compare it on and off at a low dimmer.
  - A frame gets more points, so it is redrawn less often: text goes from about 65 to 48 times a second. A picture that would drop below 20 plays as drawn, and the page says so. Nothing is cut out of it.
  - ILDA clips, Forge and the webcam shift check play as drawn. Steps are counted before Geometry, so a **Size** over 100% makes them larger.
- **Show files (`.lcc`):** Save and load cues, PPS, zones, masks, keystone, bow, wide angle, and color balance. Loading a show always blacks out first.
- **Autosave:** the running show is written every 2 seconds when it changes, so a crash loses at most the last few seconds. At the next start the console asks whether to restore the last session. **Restore** loads it like a show file: blackout, then DISARMED. **Not now** keeps the fresh show and sets the old one aside as `older.lcc` in the `autosave` folder of the media library. Until you press Restore, zones and masks are the defaults, not the ones you had. Edits staged in Blind are not autosaved.

## 6. OSC and Companion Safety Rules

The engine listens for OSC over UDP on port `9000`, or the port saved in its input settings (`--osc-port` wins for one session). Read-only status feedback is off until a target is saved or `--osc-feedback HOST:PORT` is passed.

- **OSC can never ARM or turn LASER ON.** No such OSC address exists. Arming is only possible from the local operator console.
- **`/lasercube/blackout` always works** from any state: laser off at once, the console stays ARMED (LASER ON in the console relights). Never rate-limited.
- **`/lasercube/disarm` always works** from any state: laser off and DISARMED (ARM, then LASER ON, to relight). Never rate-limited.
- **`/lasercube/mode` (`show` or `burn`) always disarms** before switching modes.
- **`/lasercube/cue/<1..11>`** selects the active cue pad only; firing cues while DISARMED never emits light.
- **`/lasercube/dimmer`** accepts a float (`0.0-1.0`) or int (`0-100`).
- **Rate limits:** Cues 20/s (burst 10), dimmer 60/s (burst 30), mode 2/s. Dropped messages increment `osc_dropped` in `/api/state`.
- **Feedback safety:** All `/lasercube/status/...` paths are read-only outputs and are ignored if received as input.

See [tools/osc-templates/README.md](../tools/osc-templates/README.md) for Stream Deck XL (Bitfocus Companion), QLab, and Millumin setups.

## 7. Hardware Lock

One switch stops every path to real laser light, whoever drives the engine (console, API, OSC, DMX, MIDI, timecode, walkthroughs, `--supervised`, `--multi-dac`). The simulator stays usable. It is `PAUSE.json` at the repo root, managed only with the `pause` command:

```bash
lasercube-control pause set --by DAVE --why "maintenance"   # lock (the reason is optional, one line, public)
lasercube-control pause status                              # local file + origin/main
lasercube-control pause clear --by DAVE                     # unlock
```

Commit and push `PAUSE.json` so the other machines see it. A lock on `origin/main` locks every machine that can reach GitHub, even before it pulls.

- **Fail-safe:** with `--allow-usb`, a locked, unreadable, corrupt or **missing** `PAUSE.json` all count as locked. Deleting the file never unlocks.
- **While locked:** ARM and LASER ON return `423 Locked`, the console shows `Hardware locked by WHO at WHEN: WHY` in amber and disables ARM, and hardware walkthroughs refuse to start.
- **If it appears while the cube is lit:** the engine blacks out within 500 ms (measured: at most 245 ms), logs `Blackout: hardware locked (<source>)` once and stays dark. A lock pushed from another machine arrives within about 20 to 35 s. For an immediate stop, press BLACKOUT, the E-stop or turn the keys off.
- **Reboots:** the lock is a file, so a restarted engine or PC comes back locked.
- **Where the file is:** `serve` logs the lock file path at start. It uses `--lock-dir`, else `$LASERCUBE_LOCK_DIR`, else the nearest `PAUSE.json` above the working folder or the program. `pause` uses the same rule.
- **It is not access control.** Anyone who can run the program can clear it; the keys, interlock and E-stop remain the safety controls. The engine never sets or clears the lock by itself.
- The old `PAUSED` first line in `STATUS.md` and the `PAUSED` file no longer do anything (retired in T195).

## 8. Troubleshooting

### USB disconnect or device not found
- **Immediate behavior:** A USB drop mid-stream disarms within one feeder tick, stops all USB writes, sets `usb.connected = false`, and keeps `/api/state` responsive.
- **Physical recovery:** Unplug Micro-USB, wait 10 seconds, and plug straight into a rear motherboard USB port (avoid front-panel or unpowered hubs). Check that the DC power barrel jack is seated firmly; a loose DC plug resets the cube and drops USB.
- **Reconnect:** Automatic (`USB_AUTO_RECONNECT = true`, Dave's T47 call). After a drop the engine blacks out, then retries every 1, 2, 4 ... up to 30 s. Each try sends `SET_OUTPUT(0)` and verifies `0x81 == 0`; it never arms. When the link is back the console still reads DISARMED: press ARM and LASER ON again (and GREEN on the E-stop box if the cube asks). After 3 automatic reconnects in 10 minutes it stops retrying (the event log says so) and you click Connect by hand; check the cable before you do. Clicking Disconnect never reconnects by itself.
- **macOS `libusb` warning:** Never install or link Homebrew `libusb 1.0.29` on Apple Silicon / macOS 26+ (known `IOUSBHostFamily` kernel panic). Prebuilt binaries and `Cargo.toml` bundle vendored `libusb 1.0.27`.

### Fan noise
- The LaserCube internal cooling fan runs whenever the unit is powered and keys are ON.
- If fan noise is disruptive (headache, quiet room, between sessions), press **BLACKOUT**, turn both keys OFF, press the red E-stop IN, and power down the cube. Run `lasercube-control pause set --by NAME` (and push `PAUSE.json`) so no remote or scheduled hardware session starts until the room is ready.

### Camera checks (`--cam-url` and `--camwatch-log`)
- **Native MJPEG (no Python needed):** Start the server with `--cam-url http://127.0.0.1:8770/stream`. The background decoder checks frames at ~0.5 Hz without touching the output path.
- **External `camwatch.py`:** Alternatively pass `--camwatch-log path/to/camwatch.jsonl`.
- **Stale stream:** If the camera stops delivering frames for more than 5 seconds, `cam.stale` becomes `true` and the verdict falls back to USB-only telemetry.
- **Latched warning:** If lit data flows for 3 seconds while a fresh camera frame reads `DARK`, `/api/live` sets `latched: true` and prompts to press the green RESET button once after two white flashes.
- **Aiming and LEDs:** Aim the webcam at a matte surface in the beam path (not directly into the aperture). Back-panel status LEDs are masked out by the detector, but a bright reflective object near the cube can still confuse readings.

### Shift check with the webcam (`calibrate-shift`)
**Not tried on a real cube yet.** It passes in the simulator with made-up camera pictures only. Confirm what it suggests by eye.

The mirrors run a little behind the light. This check draws a comb of dashes both ways, looks at it with the webcam and suggests one blanking/colour shift in points. It needs a camera stream of 1280x720 or more.

1. Aim the fixed webcam at a flat matte wall so the comb will fill about half the picture. Lock its exposure. Stop the timeline and keep the laser off. It refuses to start while `--timecode` or cue change on the beat is on, because those can swap the comb for a cue at full level.
2. With the engine running, type `lasercube-control calibrate-shift --cam-url http://127.0.0.1:8770/stream`. Add `--port` if the engine is not on 8765, and `--json` for a script.
3. It takes dark pictures, puts the comb up and waits up to 120 seconds (`--wait-secs`). Follow the normal arming order (section 3) in the console: **ARM**, then **LASER ON**. The tool cannot do this for you.
4. Leave the console alone for a few seconds. **BLACKOUT** or Ctrl-C stops the check at any time. On a Mac, closing its terminal does too. On Windows, or if it is force quit, the comb can stay up: press **BLACKOUT**.

- **What you get:** the suggested shift (about +2 to +6 is expected at 25,000 points a second), how sure it is, and how far red and blue sit from green. The colours are only reported.
- **It changes no setting.** The console has no control for this shift yet. It is `safety.path_timing.blanking_shift` in a show file.
- **Brightness:** the comb goes out at framing level, 12% at most and never above the dimmer.
- **Afterwards** it turns the laser off: DISARMED if it was disarmed before, else ARMED. Only then does the earlier cue come back. If you fire another cue during the check, yours stays and the laser is left as you have it.
- **No number without a good picture.** It says what is wrong: too dark, too bright, out of the picture, something else lit, the camera or the room light changed, or the laser not on.
- **Hardware lock:** with USB output on it refuses to run while the hardware is locked (section 7). The simulator is never locked.

### `PRESS E-STOP NOW` banner (supervised mode)
- Only `serve --supervised` prints it (section 9). It means the server stopped (hung, crashed or was killed) and the supervisor could not confirm the cube's output is off.
- **Press the red E-stop and turn both keys OFF first.** Then read the line under the banner: `GET_OUTPUT (0x81) still reads 1`, `could not open the cube` (USB still held, driver stuck) or `no LaserCube ... found`.
- The process exits with code **99**. Nothing restarts by itself. When the room is safe, restart `serve --supervised --allow-usb` by hand; it comes up DISARMED and needs ARM, LASER ON and, after the E-stop, the GREEN button as usual.

### Port 8766 unexpected traffic on Windows
- On Windows machines running Elgato Stream Deck with the Focusrite Lite plugin, that plugin probes TCP port `8766` every ~33 seconds with non-HTTP traffic. `lasercube-control` safely rejects those probes with HTTP `400`. To avoid log noise, disable that plugin or pass a different `--port`.

## 9. Supervised Mode (`serve --supervised`, opt-in)

Off by default; without the flag nothing changes. It covers one gap the in-process watchdog cannot: if the server process **hangs or crashes** with the USB cable still in, the cube keeps its output flag ON (it cannot tell a dead host from a pause in the data), and the 1.23 s UI watchdog is stuck in the same dead process.

```bash
# Live hardware, supervised
lasercube-control serve --supervised --allow-usb --port 8766
# Simulator, supervised (no USB is ever touched)
lasercube-control serve --supervised --port 8799 --osc-port 9799
```

What happens:

1. The command starts a small **supervisor** and runs the normal server as its child, with the same flags. The console, OSC, ARM / LASER ON and BLACKOUT work exactly as before.
2. The server's safety loop sends the supervisor a heartbeat every 100 ms.
3. **Server hang or crash:** after 1 s without a heartbeat (or as soon as the server dies), the supervisor kills the server, waits for it to exit, then with `--allow-usb` opens the cube on its control interface only and sends `SET_OUTPUT(0)`, clears the ring buffer and reads the output flag back. Expected time from the last heartbeat to the cube's output off: about 1.1 to 1.5 s, worst case about 3 s if Windows is slow to release USB (estimate; not yet measured on the cube). The web console goes dead at that point.
4. **The server is never restarted automatically.** The supervisor exits: code `70` if the cube was verified off, code `99` with a repeated `PRESS E-STOP NOW` banner if it could not be verified (see Troubleshooting). Find the cause in the log, then start the command again by hand; it comes up DISARMED.
5. **Supervisor killed or crashed:** the server notices at once, runs its normal hard BLACKOUT (logged as `Blackout: Supervisor link lost`), releases USB and exits (code `75`). Restart by hand.
6. **Ctrl+C** stops both cleanly (exit `0`); the supervisor double-checks that the cube's output is off.

What it does not cover: a frozen or crashed computer (blue screen, kernel hang), a stuck USB driver, a wedged cube, or a hang in the supervisor itself. **The physical E-stop and an operator with line of sight stay mandatory.** A USB line-break hardware watchdog (research R2) is the planned cover for those.

Bench check (research note test plan items 4 to 6, needs the camera and a hand on the E-stop): with a lit square on target, suspend the server (`kill -STOP <server pid>` on macOS; Sysinternals `pssuspend <server pid>` on Windows) or `taskkill /F` it, and confirm the camera goes dark and the supervisor log shows `GET_OUTPUT (0x81) reads 0`. The server pid is in the supervisor's first log line.

## 10. Forge G-code

Forge can load a strict subset of laser G-code (`.gcode`, `.nc`, `.gc`) as a burn job. The file is compiled to points before the existing safety filter. Nothing in the file can arm the laser, raise the master dimmer, or skip keep-in, keep-out, the stall guard, or blackout.

Pick the dialect yourself. The file is not sniffed.

- **GRBL 1.1** (LightBurn / LaserGRBL): S max defaults to 1000. `S` stays set across a `G0`, and the next cut uses it. `G0` itself is always blank.
- **Marlin inline**: S max defaults to 255. A `G0` clears the stored power, so the next cut needs its own `S`.

`S` above the declared S max is a load error. `G4` dwells are blank (`G4 forced blank`). A powered move outside the field or the keep-in is a load error unless **Clip powered moves** is on, in which case the outside part is blanked and the report says how much was clipped.

Field width and height are millimetres across the full scan field. `X 0, Y 0` is the lower left. `F` is millimetres per minute and becomes the burn speed, clamped to the same 0.02 to 2.0 units/s range as SVG burns. The vector speed slider does not rescale a G-code file.

Framing and Start use the loaded file. Loading leaves the output disarmed. Blackout or a USB drop pauses a running G-code job (Blackout stays ARMED, a USB drop disarms); re-frame, then Start, to continue. Stop clears the run and leaves the file loaded. **Use SVG path** goes back to the SVG artwork.

## 11. Multi-DAC (`serve --multi-dac`, v2.0 groundwork)

Off by default. With `--multi-dac` the engine drives the USB cube (with `--allow-usb`) plus two simulator DACs (`sim-1`, `sim-2`) through one router. One BLACKOUT trips every DAC at once, and a stalled or dropped DAC never stalls, dims or unblanks another (T147). The console shows a **DAC Outputs** panel with one row per DAC: `ARMED`, `DISARMED`, `OFFLINE` or `FAULTED`; hover a state for its last error.

- **FAULTED:** the DAC's device-level hard cut failed during a blackout (T133), so the engine could not confirm its output was cut. A faulted DAC stays dark and refuses ARM, including the next LASER ON, while the other DACs re-arm normally. Find out why first (for the cube: keys, E-stop, USB) before clearing it.
- **Clear fault (T157):** the **Clear fault** button next to a faulted DAC, or `POST /api/dac/<id>/clear_fault`. It works only while the output is **DISARMED**: press DISARM first. It resets the fault flag and reason and logs `Fault cleared on DAC '<id>'` with its source. It never arms the DAC and never sends it light; the DAC stays DISARMED until the normal ARM, then LASER ON. A faulted Helios USB DAC is opened again on a successful clear: `STOP`, then the shutter closed, still DISARMED. If it is not plugged back in, the clear is refused and the fault stays.
  - `200`: cleared (or the DAC was not faulted). `202`: queued behind a DAC busy in a write, or still opening a replugged Helios; its row updates when the clear lands.
  - `409 Conflict` (JSON `error`, `dac`): refused, fault kept. The output is ARMED or LASER ON, the DAC is armed or stuck, it faulted again after you asked, or a Helios DAC did not come back on USB.
  - `404 Not Found`: no DAC with that id, or `--multi-dac` is off.
  - **While hardware locked** Clear Fault still works (it lights nothing); ARM and LASER ON stay `423 Locked`.

## 12. SVG Import (Clips and Forge)

Both the Clips tab and Forge read SVG through the same importer (`src/svg_doc.rs`). The full supported subset, the paint rules and the specs they follow are in [docs/plans/svg-import-overhaul.md](plans/svg-import-overhaul.md), sections 4 to 7.

- **Drawn:** `path` (every command, including curves and arcs), `line`, `polyline`, `polygon`, `rect` (rounded too), `circle`, `ellipse`, `use`/`symbol`, nested `svg`, groups with `transform`, colours from attributes, `style=""` and simple `<style>` rules.
- **Colour:** the stroke colour is drawn. A filled shape with no stroke is drawn as an outline in its fill colour (no hatch in v1). Art with no colour at all is drawn white, as before. A colour the importer can't read is ignored with a warning; it no longer turns the shape full white. Black art stays black, so it is invisible, and the load warns.
- **Not drawn, with a warning:** `text`, `image`, `%` and `em` sizes, descendant CSS selectors, filters, masks. Animation inside the SVG (SMIL) is not read yet.
- **Sequences:** a numbered SVG sequence uses one scale for every file, so motion in the artwork stays. **SVG framing** in the Clips tab picks Artwork (fit every frame, default) or Page (the first file's viewBox, for art that enters from off the page). It applies at import.
- **Playback:** Loop (default), Once then blank, Once and hold the last frame, or Ping-pong. Change it any time; the clip info line says `done, blank` when Once has finished.
- **Errors:** a broken file is refused with the line and column, and nothing in the library changes. Warnings show under the selected item and in the session log, and Forge lists them under the job notes.
- Nothing here changes the dimmer, zones, dwell guard or arming. Every SVG frame still goes through effects, then SafetyFilter.

## 13. Bug reports

Choose **Help, Report a problem**, or open `/report` if the console fails to load. Opening the composer freezes the last 60 seconds immediately. Save a report, then **Copy for Support**. Reports stay on this machine. Record what you physically saw; the engine never treats USB or software state as proof of physical safety. Space and Esc still Blackout on the live console. The `/report` recovery page does not send laser or engine commands.

## 14. Timecode input (`serve --timecode mtc|ltc|osc`)

Off by default. With it on, an external clock picks the cues of the show timeline by their start times, and the timeline's own Play, GO and BACK are refused. It never arms, never turns the laser on and never changes a limit. BLACKOUT always wins.

```bash
# LTC: a line or interface input. Leave out --audio-device for the default input
lasercube-control serve --timecode ltc --audio-device "Scarlett"
# MTC: a MIDI input
lasercube-control serve --timecode mtc --timecode-port "IAC"
```

LTC and MTC are followed the same way:

- **Lock:** 5 frames in a row (`--tc-lock-frames`). Then the cue for that position fires, as a normal cue pick.
- **Jump:** 2 frames in a row on the new position. One odd frame is ignored. Going back fires the earlier cue as a cut, without its crossfade.
- **Dropout:** the clock runs on for 0.5 s (`--tc-freewheel-ms`, 0 to 2000). Then it stops and the current cue holds. After 1 s the log says `Timecode lost` once.
- **Offset:** `--tc-offset-frames 2` fires cues 2 frames early, to make up for the time to the light. Negative is later. The default is 0.
- **Blank after a long loss:** `--tc-blank-after-s 10` fires the show's Blank pad 10 s after the last good frame, unless you picked another cue. The next lock brings the cue back, so light can return by itself if LASER ON is still on. Off unless given.

LTC only:

- Turn off sound enhancements, noise reduction and automatic gain on that input. They bend the signal.
- The frame rate and channel are found by themselves. Set them with `--ltc-fps 24|25|29.97df|30` and `--ltc-channel N` if you know them.
- Tape speed from 90 to 110% is followed. Outside that the cue holds and the log says so. A wrong `--ltc-fps` shows up the same way.
- Played backwards, LTC is not read: the cue holds until it plays forwards again.
- A missing or unplugged input is tried again every 2 s.

MTC only: a locate while the source is stopped moves the displayed time and nothing else. With `--tc-chase-on-locate` it also picks the cue.

`/api/state` shows it under `inputs.timecode`: `source`, `lock_state` (`unlocked`, `locked`, `freewheel`, `hold`, `lost`), `fps`, `timecode`, `offset_frames` and `next_cue_id`.

Checked in the simulator with a made-up LTC signal and two libltc recordings. It has not been tried with a real sound card, LTC generator or cube. Before a show, play your own timecode at framing level and check the lock, the label and the offset.
