# Changelog

All notable changes to lasercube-control and its native app, **Laser Live**, are
recorded here, newest first. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/). How to add entries is in
[README.md, Versioning and history](README.md#versioning-and-history).

**Where versions come from.** A release is a `vX.Y.Z` git tag on `main`; the
`Release (v* tags)` workflow builds and publishes it, and a tag with a suffix
(`-test.N`, `-rc.N`) is published as a pre-release. The `version` fields in
`Cargo.toml` and `shell/Cargo.toml` carry the next tag's version
(`0.9.0-test.4` now), and the release workflow refuses a tag that does not
match them (T234). Bump both before tagging.

Every entry is simulator-verified only unless it says otherwise. Live laser
emission has been checked on hardware only where an entry names the hardware
evidence. Task numbers (Txx) refer to rows in [TASKS.md](TASKS.md); decision
numbers (D1 to D6, P1, P2) to [docs/DECISIONS.md](docs/DECISIONS.md).

## [Unreleased]

On `main` after `v0.9.0-test.3`.

### Added
- **Bow and wide angle correction** (T179). Three sliders under keystone in Geometry
  straighten a picture with curved edges: **Bow X**, **Bow Y** (-25% to 25%) and **Wide
  angle** (0 to 35°). They run before the zones, masks, dimmer and guards, so a masked
  place stays dark. Saved in the show file; older shows load as before, and at 0 the
  output is bit for bit what it was. Simulator only, not tried on the cube.
- **Path optimizer, off by default** (T186). A switch in Setup, Diagnostics, saved in the
  show file as `safety.path_optimizer`. It runs on Show frames before the SafetyFilter:
  lit steps up to 0.03, dark steps up to 0.05, waits of 6 and 2 points around a jump,
  holds at line ends and by angle at corners, and at least 200 points a frame. ILDA
  clips, Forge and the shift comb play as drawn, and so does a frame that would fall
  below 20 redraws a second. The numbers are inferred, not measured on a cube (T187).
  With it off, output is unchanged.
- **Shift check with the webcam** (T175). `lasercube-control calibrate-shift --cam-url
  URL` draws a dashed comb both ways at framing level, averages ten 1280x720 pictures
  and suggests one blanking/colour shift in points, with a second pass that reports how
  far red and blue sit from green. It changes no setting and cannot arm or turn the
  laser on: you do that in the console. It refuses while the hardware is locked, and
  gives a reason instead of a number when the picture is no good. Afterwards the laser
  is off and the earlier cue is back. It does not start while timecode or the beat can
  fire cues, and its comb comes down when its terminal closes (Mac). See `docs/OPERATOR.md`. Simulator and made-up
  pictures only, not tried on a real cube.
- **LTC timecode input** (T152). `--timecode ltc --audio-device <name>` follows SMPTE
  timecode from an audio input at 24, 25, 29.97 drop-frame and 30 fps. It locks after 5
  frames, jumps after 2, runs through a 0.5 s dropout, then holds the cue. Off by
  default; it never arms. `/api/state` shows lock state, rate, offset and next cue.
  Options: offset in frames, freewheel length, and the Blank pad after a long loss (off).
  Simulator only: no sound card, LTC generator or cube was used.
- **Export from the Video studio** (T287). Save the clip as an ILDA `.ild` file, or as
  a `.llvclip`, and choose where it goes: a system save window in the Windows and Mac
  apps, the browser's own in Chrome and Edge, the downloads folder elsewhere. Frames,
  points, colors and blanking are the clip's own; the frame rate is not part of ILDA.
  **Add to Clips** works as before. The studio also fits the app's smallest window.
- **Effect rack** (T282). A new **Effects** panel with knobs for Rotate, Pulse, Wave,
  Mirror and Color cycle, up to eight on a cue. Switch one off and keep it, change the
  order, follow the active cue or edit another pad without firing it. It never arms,
  lights or fires. Changing a speed no longer makes the picture jump. A mirror left
  out for want of points now says so. Shows without effects save as before; an older
  version draws an effect that is off as if it were on.
  `node scripts/effects_acceptance.js`. Simulator only.
- **Soak test with media** (T207). `scripts/soak.js` now also fires pads that hold
  drawings, a sequence and a baked motion, checks each one is on air with light,
  and imports and deletes library items as it runs. Simulator only.
- **Bench session** (T251). One walkthrough for the whole hands-on session at the
  cube, `tools/walkthrough/bench-session.json`, with a sheet for the person at the
  PC, `docs/BENCH-SESSION.md`. New runner steps `import_clips`, `play_clips` and
  `put_on_pad`, and `walkthrough run --clips FOLDER`. A run now uses its own empty
  media library, so it leaves your clips and autosave alone. Rehearsed in the
  simulator, not run on the cube.
- **Armed reminder** (T280). Blackout keeps the laser armed, so the header now
  counts how long it has been armed with the laser off, and after 5 minutes a note
  says so, with **Disarm** and **Keep armed**. Keep armed puts it away for another
  5 minutes. A reminder only: it never disarms, blocks or changes the output.
  `/api/state` has the time as `output_state_ms`.
- **Rotate** (T281). Geometry has a **Rotate** slider and an exact number, and the
  Move tool has turn left and turn right buttons, 15 degrees a press. The picture
  turns around its own middle, live, for every cue. Safety zones are checked after
  the turn. The angle is saved with the show as `safety.rotation_deg`; older shows
  load unturned. On a phone, banners no longer cover the state pill.
- **Watch remote, iPhone and Apple Watch apps** (T278): `remotes/apple`. Blackout on
  every page, Disarm, cues, GO, level on the crown and live status. "Laser is off"
  shows only once the engine confirms it; after 1 s without that the watch says to
  press the E-stop. Built from source in Xcode, see `remotes/apple/README.md`. Run in
  simulators only, no real watch tried yet.
- **Watch remote, engine side** (T277, L47): Setup > Inputs > **Watch** pairs a phone
  with a QR code, so a watch can send Blackout, Disarm, cues, GO and level. Off until
  you turn it on. Every message is signed, and a phone that is not paired can do
  nothing. The watch cannot arm or turn the laser on, and never keeps the watchdog
  fed. `scripts/remote_client.js` is a remote without a watch.
- **Cue keys** (T275, L46): View > **Cue keys** puts pads 1 to 12 on `1 2 3 4`,
  `Q W E R` and `A S D F`, and timeline GO on `G`. Each pad shows its key. The
  switch is off every time the app starts, and no key arms, turns the laser on or
  disarms. The keys do nothing while typing, in Forge, or with Setup, Browse or an
  editor open.
- **Keyboard fixes** (T275). Enter on **No** in the walkthrough window is No; it
  used to answer Yes. A held Enter presses a button once, so GO no longer runs down
  the timeline. Arrow keys nudge right after `M`, and `M` does nothing while Setup,
  Browse or an editor hides the preview. Esc also closes a question, as Stay or
  Cancel, and still blacks out. Opening a show with the laser on asks first. Cmd or
  Ctrl `S` in an editor saves the clip, `B` also closes Browse, and the menu
  shortcuts work from a popped-out window. Arrows move between cue pads.
- **Timeline GO and BACK from MIDI and DMX** (T237, from PR #12): two new tiles on
  Setup's MIDI page, and DMX channel 16 (10 to 19 GO, 20 to 29 BACK). They never
  arm. A GO already up when the desk connects does not fire. The fixture files
  carry the channel.
- **Timeline zoom and drag** (T238): zoom in up to 32 times, turn the wheel to
  move along, and drag an entry to change its start. Refused in Blind.
- The timeline's clock sits behind the same `TimecodeSource` as MTC and OSC (T239).
- **SVG motion editor** (T205, from PR #13): Clips > Add > **Animate an SVG**
  opens a drawing over the preview and makes a moving clip of it. Draw on, draw
  off, trace, move, turn, scale, fade, color and show or hide, on a timeline with
  keys to drag. The preview shows the frames the pad will play, also through the
  output filter. `POST /api/motion` gains `play`, which sends a run of frames.
- **Undo for resets** (T271): after Reset geometry, Reset keystone or Reset color
  balance, the same button (and its Output menu item) reads Undo until that
  setting changes again.
- **Skip to Blackout** is the first Tab stop (T271).
- **A menu bar for everything** (T266): Show, Media, View, Layout, Output, Inputs
  and Help, with arrow keys and shortcuts for open, save, browse media and help.
  Live readouts moved to the bottom bar. Setup gained Cube and USB, Diagnostics,
  Session log, Problem reports, Keyboard and About, so the Diagnostics drawer is
  gone. The first fault shows in words in the header and opens its page. No menu
  arms, lights or changes the mode.
- **Right-click or long press a cue pad** to fire it, put media on it, learn a
  MIDI control or copy its OSC address. Each pad shows its pattern as line art
  (T266).
- **Silver light theme** in View, with pads and meters kept black (T266). The
  native app menu that picks Simulator or Hardware USB is now called **Source**.
- **Eleven panels you can put anywhere** (T269): Preview, Timeline, Cues, Clips,
  Master, Level, Geometry, Zones, Color, Inputs and Session log. Drag a tab to
  join, stack or split panels, resize any edge, fill the workspace, or give a
  panel its own window. The **Layout** menu has four ready layouts, saves your
  own, undoes, locks, and brings back a hidden panel. The output bar stays whole
  in the main window, and Space and Esc black out in the middle of a drag.
- **The next cue shows before you light it.** While the laser is off, the
  preview draws the selected cue, or the loaded Forge path, as a gray dashed
  outline marked **not sent** (T267).
- **Autosave.** The running show (pads, zones, masks, dimmer, timeline, MIDI
  mappings) is saved every 2 seconds when it changes. After a crash or quit the
  console offers to restore it. Nothing loads by itself, and restoring blacks out
  and disarms like loading a show file. Simulator-verified only (T268, L45).
- **Take off pad** in the Clips tab takes a clip off a pad. The pad is blank from
  its next fire; nothing on air changes (T248).
- **Setup, with OSC, DMX and MIDI pages.** Click an input lamp in the status bar
  to turn an input on, pick its port, universe or device, and watch its signal.
  OSC has a Stream Deck XL layout and status targets for lit keys, DMX has live
  channel strips and fixture files, and MIDI has a learn tile for each cue,
  Level, Blackout, Disarm and tap tempo. A level chain under the master dimmer
  shows what holds output down, and the preview says why it is dark. Nothing in
  Setup can arm or turn the laser on. Tested in the simulator only (T265, T114).
- **Inputs that change while the engine runs.** OSC, DMX and MIDI can be turned
  on, off and set up without a restart, and the settings are saved for the next
  start (`inputs.json` in the user data folder). A refused port or device
  changes nothing.
  Command line flags still win for one session and are not saved (T264).
- **MIDI learn over the console API,** with listen, confirm, cancel and remove.
  MIDI clock and a mapped tap pad now set the show tempo (T264, T109).
- **Clearer input readouts** in `/api/state.inputs`: the 16 DMX channels and who
  sends them, a second desk or the wrong universe, the last MIDI message even
  when it is unmapped, and the last 20 OSC messages with what each one did
  (T264).
- **Moving SVGs (engine).** An animated SVG, or a still one with a motion
  recipe (draw on, draw off, trace, move, fade, color), can be baked into a
  clip for any pad through `POST /api/motion`. The bake warns about frames that
  would flicker or that the safety filter would blank. There is no editor
  screen yet (T202 to T204).
- **Media browser.** **Browse** in the Clips tab opens the library large, with
  tiles that move under the pointer, sorting, and drag to a pad. The safety
  controls and live picture stay in view (T259).
- **Import folders and images.** Pick a folder or drop one on the console.
  PNG, JPG, GIF and WebP images are traced into one-frame clips (T258).
- **Content tabs.** Clips are split into **Scanner** and **Images & video**.
  The built-in patterns are in the Scanner tab and go on any pad, by the same
  rule as clips: nothing on air changes until the pad fires (T257).
- **Size control.** Geometry has one **Size** slider that scales width and
  height together, so the picture keeps its shape. X and Y stay for trim. The
  preview says **Edges cut by the safety zone** while lit points fall outside
  the keep-in zone (T261).
- **Laser controls within reach.** The Output filter is five tabs (Level,
  Geometry, Zones, Color, Show) instead of one long scroll, with the master
  dimmer pinned above them. Geometry has a position pad. The new **Move** tool
  on the preview (or the **M** key) lets you drag the picture into place and
  scroll to size it. Arming, Blackout, Disarm and the output filter are
  unchanged. Simulator-verified only (T260, L41).
- **Text clips.** Press **Text** in the Clips tab, type up to 120 characters on
  up to four lines, pick Plain or Script letters, a colour or rainbow, a size and
  a motion (Still, Scroll, Words, Type, Write, Wave, Spin or Pulse), then
  **Put on a pad**. **Edit** changes a text clip later and every pad that holds
  it follows; one that is on air changes from its next fire. Editing never arms
  or changes the output. The editor waits for a clip to load before it takes
  typing, so a slow computer cannot overwrite new words. Simulator-verified
  only (T256).
- **Video studio.** The video converter is now part of Laser Live. Press
  **Video** or **Import** in the Clips tab, or drop a movie anywhere on the
  console, mark up to 30 seconds, pick a look (Outline, Shape or Moving) and
  press **Add to Clips**. Movie and laser lines play side by side, every change
  shows at once, and **Put on a pad** takes the clip to a cue pad. No FFmpeg,
  Python or second app. Converting never arms or changes the output, and
  Blackout stays in reach. Simulator-verified only (T254, L39).
- **Drop files to import.** `.ild`, `.svg`, `.llvclip` and movies can be dropped
  on the console together (T254).
- **Pads show what they play.** A pad that holds a clip reads the clip's name
  large and the show label small, instead of the other way round (T254).
- **Windows Mode menu.** Laser Live on Windows now has the same
  **Mode → Simulator / Hardware USB** switch as the Mac app, in the window's
  menu bar. A switch needs a DISARMED session and a confirmation, posts
  `/api/disarm` (L30: Blackout stays ARMED, so it is not used here), waits for
  a clean supervisor exit and starts a fresh session with output off. Ported
  from the private RC3 Windows build.
- **Windows packages carry `PAUSE.json`.** The portable zip and the installer
  include the repo's hardware lock file as committed (unpaused today), beside
  `Laser Live.exe`, which is where the Windows Mode menu looks for it. The
  installer never overwrites a lock file already on the PC.
- **In-app updates spec (proposed, not built).**
  [docs/specs/in-app-updates-v1.md](docs/specs/in-app-updates-v1.md): a signed
  update feed and status bar badge, then **Update and restart**. Waits on
  Dave's decisions U2 to U4 (T189); he holds the signing key (L40).
- **Shutdown diagnostics (T227).** When the supervisor gives up waiting for
  the server at shutdown, the log now says why (`heartbeat_silence`,
  `deadline` or both) with the measured times, and `last-exit.json` gains a
  `shutdown` object with the step timeline and the trigger. The shell logs
  which action closed the session (`quit_menu`, `mode_change`, `session_end`
  and so on). Diagnostics only: timeouts, kill policy, blackout and exit codes
  are unchanged, and the cause of the exit 70 is still unknown.

### Changed
- **MTC waits for a lock** (T152). `--timecode mtc` now fires after 5 frames in a row, not
  after the first label. A locate while the source is stopped only moves the displayed
  time; `--tc-chase-on-locate` makes it pick the cue.
- **The master dimmer eases** (T274): a click far along it, or Home, End and Page
  keys, takes half a second to reach the new level. Drags, small steps, DMX, MIDI
  and OSC act at once. Blackout or Disarm on the way up stops it where it is.
- **Bigger preview.** It zooms to the keep-in zone; **Zones, Preview the whole
  field** goes back. An empty timeline starts collapsed. Forge keeps Framing,
  Start burn, Stop and the job status in view (T267).
- **Console finish pass, UI spec v5 (L38).** Laser Live is redrawn to the
  finish of a pro audio mixer, from Dave's screenshots of December 22:
  near-black layered panels, text mode tabs with a glowing underline, chunky
  keys, cue pads as channel cards with colored accent bars, glowing faders
  with metallic caps, LED checkboxes, a glossy Blackout key, Armed and Laser
  on rims drawn over the preview, and a status bar along the bottom. The
  Output filter dock opens with a master ring knob for the dimmer (drag,
  wheel or arrow keys; it moves the same `#dimmer` slider through the same
  in-order edit queue) and R, G and B LED meters fed by the Peak RGB readout.
  New files `src/ui/finish.css` and `src/ui/finish.js`, served at
  `/av/css/finish.css` and `/av/js/finish.js`. Layout, behavior and every
  safety rule are unchanged: starts Disarmed, two-step Arm then Laser on,
  Blackout on Space and Esc, Blind never arms, Laser on magenta apart from
  Blackout red. Simulator only.
- Version fields in `Cargo.toml` and `shell/Cargo.toml` read `0.9.0-test.4`,
  the next tag's version, now that `v0.9.0-test.3` is cut (T234 rule).

### Fixed
- **A repeated question could vanish.** With the laser on, answering a DMX or MIDI
  question could make the next one close by itself, as if Cancel was pressed. Nothing
  changed, but nobody was asked. The second question now stays until it is answered.
- **DMX off and straight back on.** On Windows the second start could be refused, saying
  the port was in use by another program. The start now waits up to 0.4 seconds for a port
  that is still closing. Seen once, in a test on GitHub's Windows machine.
- **Export from the Video studio, after a review** (T289). The Windows and Mac apps no
  longer write through a link or file that sits where the unfinished file goes, take the
  longest names a folder allows, replace the file behind a link and keep the link, and
  suggest no name Windows keeps for devices. A long movie name cut inside an emoji
  exports. The Export button keeps the keyboard focus. The `.ild` contents are unchanged.
  [Review](docs/verification/t287-ilda-export-review/REVIEW.md). Simulator only.
- **MTC labels** (T152). A lost quarter frame no longer makes a wrong time, 29.97
  drop-frame skips the right labels, playing backwards is read as going back, and a
  short dropout no longer stops the clock.
- **One tiny shape alone in the picture now goes dark after 10 ms**, like a parked
  beam (T286, L48). A file that moved the dark beam away after each pass kept it lit
  68% of the time. Any light outside the spot still resets the guard, so other
  pictures are unchanged. Simulator only.
- **LASER ON after a blackout no longer flashes the old picture** (T285). The cube
  first got the rest of the frame that was on air at the blackout, even when another
  cue had been fired since: up to 20 ms for a normal cue, a third of a second for the
  largest `.ild` frame. Now the first light is the cue that is up. Found by new tests
  that play hostile `.ild` files and motion clips at the mock cube (T188, T206).
- **Late status answers** (follow-up to CI run 52263588896). An answer from before the
  light went on could arrive after it and take the lit state off the page for a
  moment, so DMX could go on, or DMX and MIDI off, without the question. The page
  now keeps saying lit until an answer sent after that says otherwise, and those
  questions read the engine's state at the click. With no answer, nothing is sent.
  `node scripts/late_status_acceptance.js` holds and reorders the answers. Simulator only.
- **The DMX and MIDI questions hold until the change lands** (T288). The light or the
  level could change after the page looked, or after the operator answered, and the
  change still went through. The page now sends what was approved (`approved` in
  `POST /api/inputs` and `/api/midi/unmap`). If the change would darken a lit laser
  or raise it more than that, the engine changes nothing and answers 409 with its
  numbers, and the page asks again. A request without `approved` works as before.
  **Try again** on a DMX error asked nothing while the laser was on; now it asks.
  `node scripts/late_status_acceptance.js`. Simulator only.
- **The timeline's Loop box no longer flips back** for a moment after a click while
  the engine takes the change, as it could in the Mac app (T274).
- **The mouse wheel no longer changes a setting** (T274). Over a slider, or a
  number field that has focus, it scrolls the panel. The Move tool still sizes the
  picture with the wheel over the preview.
- **The rest of the UX audit** (T271, findings 10 to 30): the R, G and B meters
  follow the simulated output; four clips show at once instead of two, and Search
  opens to a readable width; SVG framing moved into the Add menu. Low windows and
  200% zoom keep two rows of pads, the Master panel and whole names in view. Touch
  screens get 44 px targets. Panel tabs were only 19 px tall to click and are 31.
  Questions no longer use the Armed amber. The preview caption covers no other
  text. Color, Arm and Laser on are written one way. Tabs, title and main region
  are named for screen readers.
- **DMX loss on a busy network.** When your universe stopped while others kept
  sending, the output stayed lit. It now goes dark after 2.5 s and disarms after
  10 s, whatever else is on the network (T264).
- **MIDI Blackout left the level at zero.** With no MIDI level control mapped,
  Laser on stayed dark until a restart (T264).
- **A stopped engine no longer looks live.** After about a second without an
  answer the console reads **Engine not answering**, in place of Laser on and
  Engine running. A Blackout or Disarm the engine does not confirm says to press
  the E-stop (T267).
- The **not confirmed, press the E-stop** warning stays up until the engine shows
  the stop in an answer to a request sent with or after it. An older answer still
  on its way could take the warning down while the laser was on (T270).
- **Replies cut off on Windows** (T272): if the engine started another program
  while it was answering the page (git, for the USB lock check or a problem
  report), the answer could be lost when that program ended. Requests such as a
  video import could then look failed although they had gone through.
- **Converting a movie no longer turns the laser off on Mac** (T273): opening a
  movie while the laser was on froze the console for a second or more, twice per
  movie, which could trip the watchdog. The page now keeps running while the
  movie is read. The watchdog is unchanged.
- **Blackout works in more places.** The button works while a question is open,
  Space works in number fields, and small windows keep it on screen (T267).
- The safety zone outline keeps all four edges in small windows (T267).
- A keep-out mask now also holds for lit moves when a blanking offset is set;
  before, a shifted point could light a move across it (T268).
- A refused setting is reported in the console and the session log instead of
  looking accepted (T268).
- The session log records keystone, dim zone and blanking offset changes, and
  gives mask positions (T268).
- The show timeline no longer jumps when the computer corrects its clock (T268).
- The session log keeps working in an open console after the engine restarts, and
  the first start no longer files the computer's report name as corrupt (T268).
- **Blackout with a drop-down list open.** Space and Esc now black out on the
  first press while any list in the console is open. A browser list used to
  take the key. Every list is now drawn in the page (T263).
- **Lost clicks in the Mac app.** **Assign to pad** in Clips and **Play** in the
  Timeline could ignore a press, because the console rewrote their labels many
  times a second and the Mac web view then drops the click (T248).
- **Video studio, late pictures.** On a slow computer a converted clip could
  still hold a wrong frame, often the first one, when a picture took more than
  two seconds to arrive. The reader now checks again instead of keeping the
  picture it had, and says the movie can't be read if it never arrives. Clips
  converted before this can hold the fault, so check them (T276).
- **Video studio frames.** On a slow computer a converted clip could hold a
  wrong frame, because a player was still blank at its first read. Every player
  now shows it is awake first. Steady no longer leaves the outlines of earlier
  frames in moving pictures: it calms camera noise only. Clips converted before
  this keep the fault, so convert them again. Simulator-verified.
- The media API test (`media_api_over_http`) reads its replies with the same
  Windows-safe helper as the other server tests, so a connection reset after
  the reply no longer fails it on Windows CI (test only; seen once, in CI
  run 50968569372).

## [0.9.0-test.3] - 2026-12-22

Test pre-release, simulator-verified only except where an entry names
hardware evidence. Tag at `c7a9ccf`.

### Fixed
- **Watchdog no longer reads Fault while a Blind question is open (L36).**
  Discard, Apply and the lit mode switch asked with the browser's own
  `confirm()`, which freezes the page and its UI heartbeat. With the question
  open for more than 1.23 s the watchdog read late in red, and on a lit cube
  it would have blacked out. These questions are now an in-page dialog, and a
  late heartbeat while DISARMED reads amber (it trips nothing), red only when
  armed or lit. Simulator-verified only.
- **A staged Blind edit is never dropped without a choice (L35).** The engine
  always kept Blind and its staged edits across a Live/Forge switch; the
  switch's event line now says so ("Blind still on, 1 staged edit kept").
  Pressing the mode you are already in while Blind is on (Live in Live) now
  leaves Blind, as the one segmented control in the spec says, and asks Apply
  to live, Discard or Keep editing when edits are staged.
- **Cube mode with no cube says why and what to do.** The Link readout says
  "No cube" (was "None") with a tooltip naming the USB error and the next step
  (plug in the cube's USB, press Connect in Diagnostics; it comes up
  DISARMED). The stage message, the ARM tooltip and the Diagnostics USB
  section say the same. The console still never opens USB by itself.
- **Camera keep-out stays in view in Blind.** The Blind strip made the output
  bar taller and squeezed the Output filter dock, pushing Camera keep-out out
  of view. The rack pane above now gives up that space instead, so the Output
  filter shows the same in Blind as in Live.

### Added
- **Preview library in the video converter (T217).** Save preview keeps the bake,
  its name and playback mode in a `video-sim` folder inside the media folder;
  Open preview lists them and works without the movie. Laser Live never lists
  them: Export for Laser Live stays the only way across. Simulator-verified only.
- **Media library and picker (T198, T199, T201, L37).** Imported `.ild`, `.svg`
  and converted video clips stay in a library on disk (512 items, 64 MiB, set
  the folder with `--media-dir`). The Clips tab is now a picker with search,
  kind filters, thumbnails, a source preview, rename and delete. Any cue pad can
  hold an item: press **Assign to pad** and pick one, or press an empty **+**
  pad. Assigning changes nothing on air; the pad reads "Next fire: name" until
  it fires. Two pads can hold different items and crossfade. Show files keep
  format v1; a show naming media this machine lacks loads, plays those pads
  blank and lists them. Space and Esc black out from the search field too.
  Simulator-verified only.
- **Video clip import (T244, L34).** The standalone converter can export a
  `.llvclip` (`lasercube-video-clip` v1). Laser Live imports that file, or an
  older `.preview` snapshot, into the Clip Player. Frames play through the
  existing effects and SafetyFilter path. Import never arms. Spec:
  `docs/specs/video-clip-import-v1.md`.
- **Empty timeline no longer errors, and Output Filter clears the footer.**
  An empty cue list omitted `entries`, so the timeline UI called `.map` on
  `undefined`. The Output Filter pane now keeps padding above Arm / Laser on
  / Disarm so Camera keep-out is not clipped.
- **Bug reporting, diagnostics and flight recorder (L33).** The engine keeps
  a 60-second rolling recorder, frozen fault snapshots and a disk-backed
  report history. Diagnostics and the independent `/report` page can save,
  pin, mark sent and Copy for Support. Reports stay local. Physical safety is
  never inferred from software or USB state.
- **Flight recorder review fixes.** Report Bug freezes the 60-second snapshot
  on open. Screenshot consent resets when the image changes. Full pinned
  history refuses a new save and keeps the draft. `/report` no longer issues
  Blackout. Report IDs use `LL-BUG-YYYYMMDD-HOST-NNN`.
- **Resizable, dockable panels (T240, T241, T242).** Drag the side panel's
  edge to resize it. The timeline is no longer a rack tab: it has its own
  deck under the preview, with a drag handle and a Collapse button, and stays
  visible beside the cues. Sizes are remembered. Both panels pop out into
  their own window, in the browser and in the native app, and dock again when
  that window closes. Arm, Laser on, Disarm and Blackout always stay in the
  main window; Space and Esc black out from every window; a popped-out window
  never sends the watchdog heartbeat. On narrow screens the timeline is still
  a rack tab. Also fixed: a timeline Loop or Length change made while another
  timeline command was in flight was dropped.
- **Show timeline (T236, decision L31).** A Timeline rack tab plays the
  show's timecode cue list with an internal clock: Play, Pause, Stop, click
  to seek, loop and length, GO and BACK, and Hold for GO on any entry. Stop
  fires the Blank pad; Pause keeps the look. Blackout keeps the timeline
  running dark so LASER ON relights in sync; Disarm and fault disarms pause
  it. Loop and length save in the `.lcc` file (an optional `timeline`
  block, left out when default). `GET/POST /api/timeline`,
  `POST /api/timeline/entries` and OSC `/lasercube/timeline/go|back|play|pause|stop`.
  It never arms, is refused while `--timecode` drives the list, and plays
  in Show mode only. Simulator-verified only.

### Changed
- Importing a clip no longer replaces what pad 10 plays. Press **Play** to put
  it on pad 10, or assign it to a pad.
- **Blackout no longer disarms (T235, decision L30).** The console Blackout
  button, `Space`, `Esc`, OSC `/lasercube/blackout`, MIDI Blackout and
  `POST /api/blackout` turn the laser off with the same hard
  `SET_OUTPUT(0)` cut but leave the console ARMED, so LASER ON alone
  relights. A separate **Disarm** button (no shortcut), OSC
  `/lasercube/disarm`, MIDI Disarm and `POST /api/disarm` are the full stop
  (ARM, then LASER ON, to relight). Every fault path (watchdogs, USB drop,
  `PAUSE.json` lock, supervisor loss, Ctrl+C, DMX) still disarms, and so do
  a mode switch and a show load. The native shell, the walkthrough runner
  and window, and the sweep, soak and update tools now post `/api/disarm`.
- Console restyle from Dave's mockups, limited to controls the engine has
  ([mapping](docs/specs/console-mockup-mapping.md)). Layout: two columns
  down to tablet landscape, stacked on phones and in portrait, with readable
  header chips, and a square beam preview that is never stretched or cropped.
  Look: BLACKOUT uses one stop red in both themes, and the console now has
  styled buttons, checkboxes, dropdowns and sliders, collapsible cards,
  uppercase section labels and a smaller state pill. Fixes: Frame rate shows a
  dash in Forge, there is no stage watermark over the Blind preview, the Blind
  button label is legible, and mode-switch messages say Live and Forge.

### Added
- SVG import overhaul (T196, T197, T200; branch `claude/project-thread-165vtg`):
  a strict in-tree XML reader and SVG document model. Curves and arcs,
  exponent and compact numbers, `circle`/`ellipse`/rounded `rect`, `use`,
  nested `svg`, group transforms, and colours from `style`, `<style>`, names
  and inheritance are now drawn instead of dropped or turned white. Numbered
  SVG sequences share one scale, so motion survives (`framing` content or
  viewbox). Clip playback modes Loop, Once, Hold and Ping-pong replace the
  unwired Loop checkbox. Unsupported content warns; malformed files are
  refused with line and column. Plain line art is bit-identical to before.
- Diagnostics shows a Last session panel: the result and stages of the newest
  walkthrough `report.md`, read-only from `GET /api/last_session` (T73,
  `6e36ccf`).
- Roadmap builder under `tools/roadmap/`: explicit status markers, a validator,
  a themed renderer for `docs/roadmap/` and a Roadmap CI workflow
  (`dfb05b1`, `0b07031`, PR #7). `ROADMAP.md` statuses updated from the
  evidence in STATUS.md and TASKS.md (`b37072d`).
- Media Picker and SVG Motion Converter spec v1 and v2 with build rows
  T196-T209; Dave's decisions M1-M4 logged as L26-L29 (`e89720d`, `9e30a4e`).
  Spec only, nothing built on `main` yet.
- Hardware evidence: packaged Laser Live `v0.9.0-test.2` drove the real cube
  over USB on Nick's laptop `illixir` (all nine light cues lit on camera, hard
  Blackout output off in 68 ms), and `tools/nick-pc` now covers both of
  Nick's computers
  ([notes](docs/verification/illixir-12-18/NOTES.md); `964cbfb`, `7e309cb`).
- Laser Forge imports a strict laser G-code subset (`.gcode`, `.nc`, `.gc`,
  GRBL 1.1 or Marlin inline dialect) as a burn job, compiled upstream of
  `SafetyFilter`. Loading never arms; Blackout pauses the job and leaves it
  disarmed (`d84c787`, PR #6).
- Project history: this changelog, a decision log
  ([docs/DECISIONS.md](docs/DECISIONS.md)), versioned UI spec files
  ([docs/specs/](docs/specs/README.md)) and the versioning rules in the README.

### Changed
- Laser Live UI spec v3 ([docs/specs/laser-live-ui-spec-v3.md](docs/specs/laser-live-ui-spec-v3.md)):
  Gaffer dropped; describes the console as built in AV Stage Slate; places
  the Output filter, Show file, Session log and Lock readout; keeps Laser On
  magenta, apart from Blackout red. v2 is marked superseded. The Claude Doc is
  renamed "Laser Live UI spec v3" with a v3 change-log row (decisions L22 to L24).

### Removed
- The unused Gaffer and Call Sheet theme blocks (`data-av-tool="av-suite"`)
  from `src/ui/vendor/av-theme.css`. Stage Slate is the one theme; nothing
  visible changes (decisions L22).

### Fixed
- Forge job settings and the clip rate could snap back: quick slider moves
  went out as parallel requests and the oldest could reach the engine last
  (a job limit raised to 120 s fell back to 60 s and the burn was refused).
  These edits now go out one at a time in edit order, like the Output filter,
  and the controls are not repainted while one is on its way. This is what
  turned UI acceptance red after `d84c787` (decision L25).
- Walkthrough runner: a heartbeat with no answer within 300 ms is sent again
  (up to 3 tries) instead of blocking for up to 3 s, so one stuck connection
  on a loaded machine no longer trips the engine watchdog mid-session. The
  watchdog itself is unchanged (decision L25).
- T195 "every control path leaves a locked cube dark" test counts from the
  moment the lock blackout reached the cube, not from the engine state flip
  (test only; decision L25).
- USB recovery test waits for the router snapshot after a slow cube replug
  instead of reading it once (`7f0fb18`, PR #5; test only).

## [0.9.0-test.2] - 2026-12-18

Test pre-release, simulator only. Tag at `4acd31d`.

### Changed
- Operator console restyled to the AV by Dave **Stage Slate** theme: vendored
  Stage Slate and Warm Paper tokens, DM Sans and IBM Plex Mono; laid out as
  header, stage, rack and output bar. Safety behaviour unchanged
  (`904bca1`, merged as PR 4 in `3c52b52`).
- Honest top bar: with no cube on USB, Output and Frame rate show a dash and
  ARM is disabled with the reason; Watchdog says why it is late; new Lock cell
  (Sim / Clear / Locked, with who and why from `PAUSE.json`); LASER ON gets its
  own magenta so it never reads as the BLACKOUT red. The engine now reports
  `heartbeat_age_ms` and `watchdog_limit_ms` in `/api/state` (`3045fb1`).

### Fixed
- Blind Apply writes only the pads, look and scan rate that Blind edited, so a
  cue change that arrived by OSC, DMX, MIDI, timecode or audio during Blind is
  no longer put back. Apply still never arms (`53ed024`, merged as PR 3 in
  `9c9b4b9`).
- A stale USB auto-reconnect timer no longer blacks out a laser that was
  re-armed after the cube came back by another path; new test p13
  (`4acd31d`).

## [0.9.0-test.1] - 2026-12-18

Test pre-release, simulator only. Tag at `8b89c3a`. First tagged build: it
contains everything from the first commit (`38c40d1`, 2026-12-17) up to the tag.
Grouped by the day the work landed; the full list is
`git log --reverse 8b89c3a`.

### Added (2026-12-18)
- **Laser Live** native app for Windows and macOS: a thin Rust shell (`shell/`,
  tao + wry + tray icon) around `serve --supervised` on loopback. Starts a
  DISARMED simulator, never arms, never passes `--allow-usb`; closing the
  window blacks out first; the shell exiting or crashing shuts the engine down
  (`eb63731`, supervisor support `44f8012`). Plan: `4c770cb`, PR #1.
- CI builds, smoke-tests (including a force-kill test) and packages unsigned
  `laser-live-*` downloads: macOS `.dmg` and `.tar.gz`, Windows installer and
  portable zip (`d6e22d3`). Install and use guide:
  [docs/NATIVE-APPS.md](docs/NATIVE-APPS.md) (`043ce0d`).
- **Blind mode** (Eos-style): console edits are staged and never reach the
  laser while the show runs; Apply or Discard never arms; dimmer, zones and
  Blackout stay live; Forge start, framing and resume are refused while Blind
  is on. A Live view is drawn from the frame actually sent (`f75c4e9`).
- **Live / Forge switch** and Blind key in the header, with a colour per mode
  (teal Live, violet Forge, striped orchid Blind) and the two views
  (`d01b88b`).
- Operator guide section "Console modes: Live, Forge and Blind"
  ([docs/OPERATOR.md](docs/OPERATOR.md), `0498097`).
- Session 1 safety-core walkthrough pop-ups for Nick (USB first, keys off)
  (`e35a11e`).
- One deliberate, fail-safe hardware lock for every emit path: `PAUSE.json`
  only, missing or unreadable counts as locked, a lock on `origin/main` locks
  too, 250 ms poll (T195, `bdb48d1`).
- USB auto-reconnect turned on, always DISARMED, flap limit 3 in 10 minutes
  (D3/T47, `a35cf3c`); opt-out flag and UI toggle (T156) and live monitor
  thermal advisories (T171) (`3a2c40b`).
- Burn speed floor: 0.02 units/s hard floor, SLOW band below 0.05, Burn-only
  point rate (D4/P2, T22, `48d566d`).
- Helios USB DAC behind `DacOutput`, fake-transport tests only (T126,
  `71780bb`).

### Fixed (2026-12-18)
- Live view no longer shows a dark frame from before LASER ON; regression test
  added (`ca1a5ad`).
- Header stays readable with the mode switch, and the Blind label is clear
  (`17de553`).
- Helios: GET_STATUS faults are surfaced and reconnect comes back disarmed
  (`3885c32`, PR #2).
- Colour-balance floor is clamped under the master dimmer (D2/T193,
  `b75bf9a`).
- Burn stall guard tracks path progress on sharp corners and narrow outlines
  (T142, `618b644`).
- Post-BLACKOUT relatch note reworded to match T6 Run 2 (T194, `40135fa`).
- Release workflow marks suffixed tags as pre-releases and fixes the
  SHA256SUMS asset glob (`8b89c3a`).

### Added (2026-12-17)
- Engine and safety core: safety filter, read-only `probe-info` on Interface 0,
  offline simulator UI (`38c40d1`); `--allow-usb` FrameSession backend with
  auto-disarm (`244d7de`); `SET_OUTPUT(0)` with `0x81` read-back on connect and
  disarm (`2a44a20`); heartbeat watchdog (`08986d8`, `e0aeaf9`); Host/Origin
  checks on API calls (`c09760c`).
- Show and Burn modes, ILDA and SVG parsers, keep-out masks, Cue Grid and OSC
  receiver (`cb94a31`); `.ild` / `.svg` clip player (`1abc0df`); ILDA test
  pattern cue (T19, `760bdc2`); `.lcc` show files (`f8fce45`); ILDA palettes
  and parse limits (T182, `0823b39`).
- Burn: mandatory framing preview before Start, multi-pass and cooldown
  (`dcee91c`); Burn-only stall guard (`d87ef03`); estimate and remaining time
  (T99, `dc10f39`); safe pause and resume with re-frame (T100, `dbac678`);
  hatch-fill planner (T106, `730f119`); over-limit plans refused (T108,
  `7f56ccf`).
- Path and optics: 25 kpps blanking and RGB colour-shift timing (T40,
  `8b6bc9f`); corner-pin / keystone warp and wizard (T77, T80, `32f0706`,
  `99b88a6`); nearest-neighbour SVG order and flicker warning (T81, T82,
  `4a25d5a`); adaptive corner dwell (T88, `4cad4ca`); per-channel colour
  balance and diode presets (`8d9c86a`, `4c7b9fa`).
- Safety extras: Show static-beam guard (T34, `1f809c2`); soft blank (T59,
  `46b9d2d`); beam attenuation zones (T98, `7ce8fd5`); segment-aware keep-out
  blanking (T128, `8f9b54b`); multi-point hot-spot guard (T139, `57edcbf`);
  black out when a pause appears while live (T143, `773bfbf`); opt-in
  supervisor that kills a hung server and blacks out the cube (T165,
  `e3576a3`); bounded USB writes with drop counter (T159, `ecff2ee`); read-only
  USB keep-alive (T155, `54008e3`).
- Live monitoring: telemetry, verdict and `/api/live` (`feba10f`); camwatch
  webcam detector and native MJPEG detector (`772e757`, `adcf9d3`); E-stop
  latch verdict (`5336530`); CAM tile (`f4c16a5`).
- Inputs: session event log and read-only OSC feedback for Companion
  (`ee7348f`); OSC rate limit (T44, `6c82816`); Art-Net / sACN receiver
  (T102, `53583b1`); MIDI learn and clock (T103, `75f3138`); audio-reactive
  gain (T110, `eaf760b`); DMX fixture profiles (T111, `36fad88`); MTC and OSC
  timecode (T121, T122, `41e7e09`, `604ff4e`); tap tempo (T107, `3d88f91`).
- Multi-DAC groundwork behind `--multi-dac`: `DacOutput` trait and
  BlackoutPlane (T117, `4dcc027`), DacRouter (T120, T123), two-stage hard cut
  (T133, `931d742`), crossfades (T125) and effect layers (T131); fault
  isolation suite (T147, `b3b6b3d`).
- Operator walkthrough runner with popup and full-screen prompters, profiles,
  REMAIN countdown, receipts and reports (`8ee6f93`, `f74fb2e`, `f2f0151`,
  `4a2401f`, `f42846c`); Nick's PC scripts (`0bf465e`, `87e92ee`).
- UI: FOH console restyle (`4dbc115`); keep-out mask editor and scale/offset
  controls (T25, `78198dd`); shortcuts help (T48); sparklines (T49); light
  theme (T61, `c56b6ca`).
- Release tooling: unsigned macOS and Windows artifacts (T35, `d1199ad`);
  GitHub Release on `v*` tags (T41, `565466c`); `.app`/`.dmg` and Windows zip
  (T84, `897baba`); smoke tests (T94, `3a40673`); THIRD-PARTY-NOTICES (T132,
  `57e0501`).
- Docs: AGENTS.md and HANDOFF.md (`e4b5345`); product roadmap v0.9 to v2.0
  (`eddaba4`); operator manual (T93, `e5d8a6b`); decision memos
  (`6b7c0f0`, `93448e7`).

### Fixed (2026-12-17)
- Never send an empty frame, which left the cube emitting only black
  (`65f99b6`).
- LASER ON arm-failure deadlock; LASER ON refused with no USB device
  (`f6d175d`).
- Dimmer changes apply live and the output filter never waits on the config
  lock (`62f9a39`).
- Esc blacks out from every focus (`4e0e7ad`); `/api/live` drops the lit frame
  at once on blackout (T65, `5802d77`); framing outline at a visible level
  capped by the dimmer (T64, `a99bdd5`); emission-path safety audit fixes
  (T89, `6a79ef7`, `7085243`).
- Config edits go out in order and state polls never repaint over an edit in
  flight (T51, `63433f2`); test and CI de-flakes (T39, T124, T141, T146).

### Hardware evidence (2026-12-17)
- First light passed at 14:10 UTC on Nick's PC; the earlier dark runs were the
  E-stop box latch, not software (`ff53a41`, see
  [docs/verification/gate2b-12-17/NOTES.md](docs/verification/gate2b-12-17/NOTES.md)).
- Hardware locked since 2026-12-17 19:22 UTC (`PAUSE.json`); nothing in this
  release has run on the cube since.

[Unreleased]: https://github.com/DaveHomeAssist/lasercube-control/compare/v0.9.0-test.3...main
[0.9.0-test.3]: https://github.com/DaveHomeAssist/lasercube-control/compare/v0.9.0-test.2...v0.9.0-test.3
[0.9.0-test.2]: https://github.com/DaveHomeAssist/lasercube-control/compare/v0.9.0-test.1...v0.9.0-test.2
[0.9.0-test.1]: https://github.com/DaveHomeAssist/lasercube-control/commits/v0.9.0-test.1
