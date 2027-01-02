---
title: Laser Live menu system and Inputs panel
version: 1
date: 2026-12-23
status: approved, steps 0 to 5 built, E8 open
source: Dave, project thread 2026-12-23 ("redo the whole menu system", "spec components first", "digital and serious no cartoons")
---

# Laser Live menu system v1

Status: approved by Dave on 2026-12-23, Inputs first (decision card, project thread). Steps 0 to 5 are built (T263 to T266, T269), except E8, OSC from other computers, which waits for N2. As built, the header is 48 px and the status bar 28 px, so the Clips picker keeps its room at 1440 x 900. Read from `main` at 629a6e0. The parts that ship become `laser-live-ui-spec-v7.md`; until then [UI spec v6](laser-live-ui-spec-v6.md) is current.

Clickable mockup: [prototypes/menu-system-v1/index.html](../../prototypes/menu-system-v1/index.html). It runs on sample data and talks to no engine. Where the mockup and this file differ, this file wins.

## 1. Goal

One place for every command, one place for every setting, and nothing in either that changes the light by surprise. An operator who has never used DMX with Laser Live can turn it on, see the desk's signal and know why the output is dark, without a command line.

**Scope read from the request:** every menu, tab and settings panel in the console, plus the Mac, Windows and tray menus. Dave saw that reading and approved the design.

**Not in scope:** what cues, clips, the timeline, geometry, zones, color and Forge controls do. They move at most; they do not change.

## 2. What is wrong today

| # | Finding | Evidence |
|---|---|---|
| 1 | **A drop-down list can swallow Blackout.** With a list open, the first Space or Esc closes the list and never reaches the page. The second press works. | Tested in Chromium on the simulator, with SVG framing in Clips. The console has 11 of these lists. Not yet tested in the Mac or Windows app. |
| 2 | **Two sets of tabs change the mode.** In Forge, clicking Cues or Clips switches to Live and disarms. Forge is both a header button and a side panel tab. | `index.html`, `tabShow`, `tabClips`, `tabBurn` handlers |
| 3 | Show files and the session log sit under the Output filter, in a tab called Show. | `dockShow` |
| 4 | Diagnostics is one long scroll holding readouts, USB connect, the last walkthrough and the bug report form. | `diagDrawer` |
| 5 | Output, source, link, lock and frame rate show twice: header and status bar. | `header.status`, `statusBar` |
| 6 | DMX, MIDI and OSC feedback need a command line. | [main.rs](../../src/main.rs); the desktop app passes none of the flags |
| 7 | Settings have no home, so each new one lands wherever there is space. | Light and Keys sit on the preview |

## 3. Rules

1. **Navigation never changes the output or the mode.** Only the Live, Forge and Blind control changes mode.
2. **Arm and Laser on exist in one place**, the output bar. No menu, shortcut, pad menu or input has them.
3. **Space and Esc are Blackout everywhere**, also with a menu, list or question open. Esc also closes what is open. Space never activates a menu item; Enter does.
4. **Nothing covers the output bar.** Menus, lists, messages, floating panels and Setup stay clear of Arm, Laser on, Disarm and Blackout.
5. **Each command has one menu.** A shortcut or a button beside the work may repeat it; a second menu may not.
6. **If output is limited, the console says by what.** See Level chain.
7. **A click that would raise the light asks first.** It never refuses.
8. **Panels stay movable.** Everything except the header, status bar and output bar is a panel the operator can place. See Panels.
9. Hardware USB is still chosen only in the native menu. The page can explain that, never request it ([mode.rs](../../shell/src/gui/mode.rs)).

## 4. Structure

Approaches considered:

| Approach | For | Against | Result |
|---|---|---|---|
| Menu bar plus one Setup area | Familiar desktop pattern, every command has a name and a home, the show screen stays clear | Two clicks to reach a setting | **Recommended** |
| Icon rail with a full page per area | Large targets | Hides cues when you leave Live, and needs icons people must learn | Rejected |
| Keep today's layout, add a Settings window | Least work | Leaves findings 1 to 5 | Rejected |

| Zone | Holds |
|---|---|
| Header, 56 px | Name, menu bar, Live / Forge / Blind, output state, source, clock |
| Workspace | Eleven panels in columns. Setup covers the columns beside the output bar when open |
| Output bar | Arm, Laser on, Disarm, Blackout. At the bottom of one column, always in the main window |
| Status bar, 30 px | Engine, watchdog, scan rate, frame rate, link, lock, then OSC, DMX and MIDI lamps |

The header readouts move to the status bar, which is always visible. A readout in fault turns red there and also shows as one short line in the header, left of the mode control. That line is a button to the page that explains it.

### Menus

| Menu | Items |
|---|---|
| Show | Open show…, Save show…, Session log, Export log… |
| Media | Browse media, Import files…, Import folder…, Convert a movie…, Write text… |
| View | Move tool, Cue keys, Blanked jumps, Light theme |
| Layout | Show, Program, Big preview, Inputs watch, your saved layouts, Save this layout, Undo layout change, Lock panels, then every panel with a check when it is showing |
| Output | Source (text), Connect cube, Disconnect cube, Cube and USB, Level, Geometry, Zones, Color, Reset geometry, Reset keystone |
| Inputs | OSC, DMX, MIDI (each with its state), Map MIDI controls…, Stream Deck buttons…, Save fixture files… |
| Help | Keyboard shortcuts, Diagnostics, Report a problem…, About Laser Live |

Shortcuts: Cmd or Ctrl with O, S and B for Open show, Save show and Browse media; M for the Move tool; ? for the keyboard page. In an editor, S saves the clip. With View › Cue keys on, 1 2 3 4, Q W E R and A S D F fire pads 1 to 12 and G is timeline GO; it starts off (T275, L46). No shortcut arms, turns the laser on or disarms.

### Panels

Dave, 2026-12-23: "make sure the panels stay reconfigurable though, if anything increase that by a factor of 3, definitely don't take it out".

| Today | New |
|---|---|
| 2 panels: side panel and timeline | 12 panels: Preview, Timeline, Cues, Clips, Effects, Master, Level, Geometry, Zones, Color, Inputs, Session log |
| Resize each on one edge | Resize every column and every panel in it |
| Collapse the timeline | Hide or show any panel, or let one fill the workspace |
| Pop out 2 | Pop out any panel |
| Fixed places | Drag a tab to add it to another panel, place it above or below, or start a new column |
| Reset sizes | Four built-in layouts, any number of saved ones, and undo |

**Moving a panel**

| Drop on | Result |
|---|---|
| A tab strip or the middle of a panel | Joins it as a tab |
| Top or bottom third | Its own panel above or below |
| Left or right edge | A new column, when there is room |
| Outside the workspace | Pops out |

The target lights up blue and says what will happen before you let go. Each panel also has a menu button with Fill the workspace, Pop out, Move up, down, left and right, and Hide, so nothing needs a drag. Resize bars take arrow keys (Shift for bigger steps) and double-click to even out.

**Rules**

1. Arranging panels never changes the output, the mode or a cue.
2. The output bar cannot be moved out of the main window, hidden or covered. A floating panel slides off it.
3. Space and Esc black out during a drag, during a resize and from a popped-out window. Esc also drops the drag and leaves the layout as it was. Use pointer events, not browser drag and drop, which held back the keys in WebKit.
4. Hiding a panel never turns anything off. Hiding Inputs leaves DMX running. If Master is hidden, the reason for a dark output still shows over the preview.
5. In Forge, the Cues tab becomes Forge job and comes to the front. If it is hidden, choosing Forge shows it.
6. In the desktop app a popped-out panel is its own window and can go to another screen, as today. It never sends the UI heartbeat. Closing it docks the panel where it was. The mockup floats it inside the page.
7. Unsaved timeline edits still stop the timeline from moving to another window.
8. Layouts are saved on this computer, not in the show file. A saved side panel width and timeline height carry over the first time. A layout that no longer loads falls back to Show.
9. Smallest column 210 px, or 330 px for the one with the output bar. Smallest panel 72 px high. A panel too small for its content scrolls inside itself.
10. Below 900 px the panels stack in fixed tabs, and saved layouts are left alone.
11. Lock panels is off unless chosen. It only stops accidental drags; it has nothing to do with the laser.

### Setup

Opens over the preview and timeline, as the media browser does. The column with the output bar stays live. While the laser is on, a small live output view sits at the bottom of the page list.

| Group | Pages |
|---|---|
| Inputs | OSC, DMX, MIDI |
| Output | Cube and USB |
| System | Diagnostics, Session log, Problem reports, Keyboard, About |

### Native menus

| Menu | Mac | Windows | Change |
|---|---|---|---|
| Laser Live | About, Hide window, Quit | none | Unchanged |
| Edit | Undo to Select all | none | Unchanged |
| Source | Simulator…, Hardware USB… | Same | Renamed from Mode, which clashes with Live and Forge |
| Tray | Status, Show, Hide window, Disarm (laser off), Quit | Same | "DISARM" loses its capitals |

Native menus stay this short on purpose. An open system menu probably takes the keyboard, so Space and Esc would not black out. **Likely, not tested.** Check it on both systems before adding any native item.

### Where everything goes

| Today | New home |
|---|---|
| Header readouts | Status bar |
| Diagnostics button and drawer: engine, output, camera, last walkthrough | Setup, Diagnostics |
| Diagnostics: USB, multi-DAC, auto-reconnect | Setup, Cube and USB |
| Diagnostics: OSC readout | Setup, OSC, and the OSC lamp |
| Diagnostics: bug reports | Setup, Problem reports. `/report` stays as the fallback |
| Preview: Light, Keys | View menu, Help menu |
| Preview: Move | Stays, and in the View menu |
| Side panel, timeline and Output filter dock | Panels, see above. The Show layout starts close to today's arrangement |
| Side panel tab: Forge | The Cues tab becomes Forge job in Forge mode |
| Side panel tab: Timeline (phone) | Stays on phones; stops changing the mode |
| Clips: Add, Browse | Stay, and in the Media menu |
| Dock tab Show: show file, log | Show menu; log also in Setup |
| Zones: Blanked jumps | View menu. It is a preview overlay, not a filter |
| Pop out buttons, timeline collapse | Each panel's menu button, and dragging. The Layout menu shows and hides |

## 5. Look

A rack unit, not a settings page. Revised 2026-12-23 after Dave turned down the first, flat version; he likes this one. The reference is his Redline mixer: black panels, lit meters, machined controls, colored channel marks. Still digital and serious: no emoji, mascot or cartoon.

| Part | Drawn as |
|---|---|
| Panels and keys | Black metal with a top highlight and a real edge. Corners 6 to 12 px |
| Controls you move | Metal fader caps on a lit track |
| Values you only read | Lit segment meters, black glass readouts and a plain ring with no pointer or knob face, so nothing looks draggable that is not |
| Cues | Each pad shows its own pattern as line art in beam colors, with a colored bar. The same art marks the cue on the MIDI map and the Stream Deck keys |
| Icons | One set of 24 px line icons, one weight, always beside a word or a number |
| Preview | Beam with a soft glow and a white core |
| Light theme | The same unit in silver. Readouts, pads and meters stay black glass, so lit colors read the same |

- DM Sans for words, IBM Plex Mono for values, addresses and times. Sentence case. Nothing under 11 px.
- State colors keep their meaning: green receiving, blue waiting or selected, amber armed, limited or lost, red error, magenta Laser on, violet Blind. Only Blackout is a red key. It stays the largest control, with medium weight letters, a thin edge and little glow (Dave: "a tad less bold").
- OSC is cyan, DMX is lime and MIDI is violet in the page list and headings. The lamp beside each name carries the state, and its shape changes too: round, hollow, diamond, square.
- Motion only shows something live: the beam and the signal trace. Reduced motion stops both.

This extends the mixer finish of v5 (L38) to the header, menus, Setup and status bar. The silver theme replaces Warm Paper in the console. Its tokens are in the mockup.

### From the design audit

The [audit](https://claude.ai/artifact/8xcQhjTbAPkjASjtPwRocd) measured today's console on the simulator. Dave, 2026-12-23: "go", and stop asking. These are in the build.

| Finding | Change |
|---|---|
| The drawing zone fills 15% of the preview panel at 1440 x 900 | Zone fits the panel height |
| An empty timeline takes 26% of the window | An empty timeline shows its transport row only |
| A cue is invisible until the laser is on | The preview shows the next cue as a gray dashed outline with its name and "No light". Gray and dashed only, so it never reads as live |
| The dimmer appears twice | The fader sets the dimmer. The ring only reads the output level after DMX and MIDI, and cannot be dragged |
| Forge framing, Start and Stop fall below the visible area | All three stay fixed at the bottom of the Forge panel |
| No state for a silent engine | "Engine not answering" in red in the status bar and over the preview. Readouts show "--", never the last value. Blackout stays clickable, and the message says to use the E-stop or key |

The console opens dark on every computer. Silver is chosen in the View menu and remembered.

## 6. Components

Sizes: rows and controls 32 px, 44 px with a touch screen. Every component has a visible focus ring and works from the keyboard.

### Input components

| Component | Purpose | States |
|---|---|---|
| C1 Input lamp | 10 px LED plus word | See the table below |
| C2 Status bar lamps | OSC, DMX, MIDI. Click opens that page | As C1 |
| C3 Input switch | Turns one input on or off, at once | Off, On, Working (disabled until the engine answers) |
| C4 Connection form | Settings as a draft, with Apply and Revert | Clean, Changed, Invalid, Applying, Failed |
| C5 Choice row | Two to four choices, all visible | Selected, focused, disabled |
| C6 Pick list | Drawn in the page, never a browser list (finding 1) | Closed, open, empty, item missing |
| C7 Number field | Keeps what was typed; says the allowed range | Normal, invalid, disabled |
| C8 Signal readout | Level, sender, time since the last packet | Receiving, waiting, lost, off |
| C9 Channel strips | One meter per DMX channel, with its value and what it means. Channels 1 to 4 by default. 5 to 16 open on request, narrow and gray | Live, no signal, not applied |
| C10 Message list | Newest OSC messages with the result | Empty, live, ignored |
| C11 Status target list | Where OSC feedback goes | Empty, sending, off, refused |
| C12 Control map | One tile per action, laid out as pads, a level meter and three keys | None, mapped, listening, captured, already used, waiting for pickup |
| C13 Notice | One line above the form, with an action if there is one | Information, warning, error |
| C15 Stream Deck keys | The suggested XL page, 8 by 4. Click a key to copy its OSC address. Keys light only when status is being sent | Lit, unlit, spare |
| C14 Level chain | Dimmer × DMX × MIDI = output level | Hidden parts when an input is off; the limiting part is amber |

**C1 words**

| Lamp | OSC | DMX | MIDI |
|---|---|---|---|
| Dark | Off | Off | Off |
| Hollow blue ring | Listening | Waiting for signal | Connected, idle; or Waiting for device |
| Green | Receiving (message in the last 2 s) | Receiving | Receiving (message in the last 2 s) |
| Amber diamond | none | Signal lost; Two senders | Device unplugged |
| Red square | Port in use | Port in use | Cannot open device |

**C3 and C4 rules**

- The switch acts at once. Form edits do nothing until Apply, so typing a universe never interrupts a show.
- Apply opens the new connection first and closes the old one after. If it fails, the old one keeps running, the draft stays and C13 says why.
- A form with a draft keeps it while Setup is open. Leaving the page drops it.
- Settings save on Apply and on switch, and load at the next start.

**C12 learn steps**

1. **Learn**: the tile reads "Press or move a control" with a 10 s countdown. Other Learn buttons are disabled.
2. **Captured**: the tile shows the control. If another action uses it, it names that action. Both may be kept.
3. **Save** or **Cancel**. At 0 s nothing changes and the message is "No control pressed. Nothing changed."

While learning, no MIDI control does anything, Blackout included. That is how the engine works today. The tile must say "MIDI is paused" while listening. Space and Esc still black out.

**C14** sits under the master dimmer in the Master panel. It is what answers "why is it dark?". When output is at 0% with the laser on, the preview says the cause: Waiting for DMX, DMX signal lost, DMX level is 0%, MIDI level is 0% or Dimmer is 0%.

### Shell components

| Component | Rules |
|---|---|
| S1 Menu bar | Standard menu bar keys: arrows move, Enter opens and activates, Tab leaves. One tab stop. Hover switches menus only when one is open. Below 900 px it becomes one Menu button |
| S2 Menu item | Check, label, shortcut or state. "…" only if it asks for more. Disabled items stay visible |
| S3 Setup page | Title, switch if it has one, state, Close setup. Only the page body scrolls |
| S4 Pad menu | Right-click, long press or the menu key on a cue pad: Fire, Put media on this pad…, Learn MIDI control…, Copy OSC address |
| S5 Question | Sits over the preview, not modal, so Blackout can still be clicked. Today's question blocks the mouse everywhere else. The first choice listed has focus, and Tab stays inside |
| S6 Message | One line for 3.5 s, bottom of the preview area. Never over the output bar |
| S7 Panel | Tab strip, menu button, body. States: docked, tabbed, filling, floating or own window, hidden, being dragged |
| S8 Resize bar | 7 px, column or row. Focusable, unless panels are locked |
| S9 Drop target | Blue outline with the result in words |
| S10 Layout | Named list of columns, panels, tabs, sizes and floating panels. Built in ones cannot be overwritten |

Close setup returns to the preview. Esc does not close Setup, so a Blackout never loses the operator's place.

## 7. Inputs pages

### OSC

- **Connection:** Listen port (1024 to 65535, default 9000). Accept from: This computer. The Network choice appears only if Dave approves N2.
- **Stream Deck XL:** the layout from [the Companion page](../../tools/osc-templates/README.md), drawn as keys. It shows what the buttons will look like. It cannot tell whether a Stream Deck is plugged in, and must not say so.
- **Last messages:** time, sender, address, value, result. Ignored messages show why. Dropped count.
- **Send status to:** computer, port, state, Remove, Add. Helper text gives the Companion values, 127.0.0.1 and 12321. The state reads "Sending", never "Connected": OSC feedback is one-way.
- **Addresses:** the command list, from the same source as [addresses.json](../../tools/osc-templates/addresses.json).

### DMX

- **Connection:** Art-Net or sACN, universe (0 to 32767, or 1 to 63999), start address (1 to 497), network.
- **Signal:** level, sender, last packet, and "Dark after 2.5 s, disarm after 10 s".
- **Channels:** 1 to 4 as strips. Show 5 to 16 opens the rest: 5 to 14 are gray and say "read, but not applied yet", 15 and 16 say "not used", because the engine reads them and does nothing with them.

### MIDI

- **Device:** pick list of connected devices. A saved device that is missing stays selected and reads "Waiting for device".
- **Last message:** any message from the device, mapped or not.
- **Controls:** Level, Blackout, Disarm, Tap tempo, then the cues. Saved in the show file, and the page says so. Opening a show replaces them.
- Level shows "Move fader to N% to pick up" until the fader reaches the current level.

### Questions while the laser is on

| Action | Question | Choices, focus first |
|---|---|---|
| Turn DMX on with no signal | Output goes dark until the desk sends a signal | Turn on, Cancel |
| Turn DMX off, and output would rise | DMX holds output at 6%. Turning it off raises output to 10% | Blackout then turn off, Turn off and keep light, Cancel |
| Turn MIDI off, and output would rise | Same, for MIDI | Same |
| Remove the Level control, and output would rise | Same | Same |

In any other state these act at once. Inputs and MIDI maps act at once in Blind too; they are not staged.

## 8. Engine work this needs

| # | Change | Why |
|---|---|---|
| E1 | Start, stop and reconfigure OSC, DMX and MIDI while running | Each is a thread with no stop today |
| E2 | `GET /api/inputs`: settings, state, networks, MIDI devices | Fills the forms and pick lists |
| E3 | `POST /api/inputs`: one input's settings, checked, applied, saved. Refused settings change nothing. With `approved`, a DMX or MIDI change that darkens or raises a lit laser beyond it answers 409 with `light` and changes nothing (T288) | C3, C4 |
| E4 | `POST /api/midi/learn` (start, confirm, cancel) and `POST /api/midi/unmap` | The engine can learn but has no route, and no remove |
| E5 | Save input settings in the per-user data folder. Command line flags win for that session and are not saved | Nothing stores them today |
| E6 | State adds: DMX channel values, sender, packet age at any level, two senders; MIDI connected, last message, pickup; OSC last messages with result | C1, C8, C9, C10, C12 |
| E7 | `GET` for the two fixture files | Save fixture files… |
| E8 | OSC on the network, off by default | Accept from: Network |

New routes use the same Host, Origin and JSON checks as the rest. None can arm or turn the laser on, and that needs a test for each.

**Bugs to fix with it**

| # | Bug | Effect |
|---|---|---|
| B1 | The DMX loss check runs only when the port has been quiet for 50 ms | If other universes keep arriving, the 2.5 s dark and 10 s disarm may never happen |
| B2 | MIDI Blackout and Disarm set the MIDI level to 0, and only a mapped Level control raises it | With no Level control, Laser on stays dark until a restart. Blackout already cuts the light itself, so the level should not change |
| B3 | Turning DMX off must return its level to 100% | Otherwise output stays dark |

These come from reading the code and have not been reproduced. Reproduce each with a failing test first. Credit: engine findings from the Inputs build thread.

## 9. Build order

| Step | What | Done when |
|---|---|---|
| 0 | Replace the browser lists with C6 (finding 1) | A test opens each list, presses Space and Esc once each, and sees Blackout, in Chromium and in the Mac web view engine |
| 1 | E1 to E7 and B1 to B3 | Rust tests with synthetic Art-Net, sACN, MIDI bytes and OSC; each new route proven unable to arm |
| 2 | Setup with the three Inputs pages, lamps and Level chain, opened from the status bar | UI test covers every C1 state, both themes, 1440, 1920 and phone |
| 3 | Panels (S7 to S10): replaces `panels.js` and extends its native pop out windows from two panels to all | Every row of both Panels tables has a test, in Chromium and in the Mac web view engine. Blackout is tested mid drag and from a popped-out window. Today's panel tests still pass or have a named replacement |
| 4 | Menu bar, header and status bar, Setup's other pages; the drawer, Show tab and Forge tab go | Every row of "Where everything goes" has a test that reaches it. No navigation click changes mode or output state |
| 5 | Pad menu, native menu names, E8 | Shell self-test passes on Mac and Windows |

Steps 0, 2 and 3 can each ship alone. Step 2 gives DMX, MIDI and Stream Deck setup without waiting for the rest. Existing control ids stay when a control moves, so the current tests keep their meaning.

All of it is tested on the simulator. A real desk, MIDI controller and Stream Deck still need a check by a person before any page is called verified.

## 10. Open for Dave

| # | Question | Recommended | If unanswered |
|---|---|---|---|
| N1 | Build this structure? | **Decided 2026-12-23: yes, in the order above, Inputs first** | |
| N2 | May OSC accept commands from other computers? | Yes, off by default. OSC has no password, so any device on that network could fire cues, change the dimmer or black out. It could not arm | E8 waits; the choice is left out. Still open: it lets other machines control the laser, so it needs Dave's own yes |
| N3 | DMX strobe cap (T105) | Yours to set. Today it runs 1 to 25 Hz with no cap | No cap; the page shows the rate in Hz |

Later, with a place kept under Inputs: audio and timecode. Both exist in the engine behind flags; audio is v1.5 scope.
