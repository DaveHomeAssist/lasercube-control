---
title: Watch remote for Laser Live
version: 1
date: 2026-12-27
status: approved by Dave 2026-12-28 ("build it now"); step 1 built (T277); apps for steps 2 and 3 built, not tried on a real watch yet (T278)
source: written in the repo (Dave, project chat 2026-12-27, "create the spec")
---

# Watch remote for Laser Live v1

A watch app that runs the show from your wrist: Blackout, Disarm, cues, GO,
level and live status. Apple Watch comes first. Wear OS follows on the same
protocol. The watch talks to your phone, and the phone talks to Laser Live.

The watch can always make the laser darker or stop it. In this version it
cannot arm it or turn it on (decision W1, L47).

It is a remote, not an emergency stop. It depends on a watch, a phone, Wi-Fi
and a computer all working. The keys and the E-stop stay within reach.

## 1. What it does

| Control | On the watch | In the engine | Works when |
|---|---|---|---|
| Blackout | Large button on every page, and double tap | Same hard cut as Space: laser off, stays armed | Always |
| Disarm | Small button on the Main page | Full stop | Always |
| Cue | The show's own pads, with names and colors | Same as an OSC cue | Live mode |
| GO | Main page, only when the show has a timeline | Timeline GO | Live mode |
| Level | Ring turned with the crown | Master dimmer | Live mode |
| Status | Top line on every page | Laser on, armed, disarmed, cue, level, faults | Always |

In Forge mode the watch shows status, Blackout and Disarm only. In Blind, it
acts on the live output, as OSC does today, and never on staged edits.

**Left out:** Arm, Laser on, mode switch, zones, geometry, show files, Forge
jobs, hardware lock, USB connect.

## 2. Screens

![Five watch screens: Main, Cues, Level, After Blackout, Not confirmed](../../prototypes/watch-remote-v1/watch-screens.png)

[Open the drawing](../../prototypes/watch-remote-v1/index.html). It is not
connected to anything.

- Swipe sideways between Main, Cues and Level. The crown never changes page.
- **Blackout** needs one tap, asks nothing and is on every page. Double tap
  does the same on watches that have it.
- **Level** needs a tap on the ring before the crown moves it, and goes back to
  sleep after 5 s, so a sleeve cannot raise the brightness. One click of the
  crown is 1%.
- If DMX, MIDI or audio holds the output lower than the dimmer, Level shows both
  numbers.
- The look follows the console: black rack hardware, magenta for laser on, amber
  for armed, red for Blackout only. The watch app is dark only. The phone app has
  light and dark.
- Touch targets are at least 44 points. Every control has a VoiceOver label, and
  no state is shown by color alone.

### What the wrist feels

| Event | Haptic |
|---|---|
| The engine confirmed it | One success tap |
| Refused, for example a cue in Forge | One failure tap, with the reason on screen |
| Stop not confirmed | Repeated alert taps until answered |

## 3. When a stop is confirmed

The watch never says "off" because a button was pressed.

1. Tap. The screen shows "Sending".
2. The engine answers that the output is no longer Laser on. With no answer, the
   phone sends the stop again every 300 ms.
3. With a cube connected, the watch reads "Laser is off" only once the cube's own
   output flag reads 0. In the simulator, step 2 is enough and the screen says
   "Simulator".
4. After 1 s without that: **Press the E-stop. Blackout was not confirmed.** It
   stays until a later answer proves the stop. This is the console's own 1 s rule.

The output flag is what the cube reports in software. It is not a measurement
of light.

## 4. How it connects

```
Apple Watch  --Bluetooth or Wi-Fi-->  iPhone app  --Wi-Fi-->  Laser Live engine  --USB-->  cube
Wear OS      --Data Layer--------->  Android app --Wi-Fi-->  (same listener)
```

| Way | Verdict | Why |
|---|---|---|
| **Watch, phone, engine** | **Chosen** | A message from the active watch app [wakes the iPhone app in the background](https://developer.apple.com/documentation/watchconnectivity/wcsession/sendmessagedata(_:replyhandler:errorhandler:)), so the phone can stay in a pocket. The same shape works on Wear OS |
| Watch straight to the engine | Test later | watchOS allows HTTP but [blocks sockets, UDP and WebSocket](https://developer.apple.com/documentation/technotes/tn3135-low-level-networking-on-watchos) for an app like this. An [Apple engineer says](https://developer.apple.com/forums/thread/785846) local network requests do not work by default |
| OSC from the watch | No | It is UDP, which watchOS blocks, and OSC has no password |
| Web page on the watch | No | No crown, haptics, double tap or stop confirmation we control |

**So the iPhone has to be near the watch and on a network that reaches the
computer.** Plain Wi-Fi is the supported case. A Tailscale address may also work,
but the remote is for someone who can see the beam.

### Losing the connection

- The laser keeps doing what it was doing. A watch app is paused every time the
  wrist drops, so a lost watch cannot mean "stop".
- The watch shows "No link. Laser state unknown", never the last known state.
- The console's 1.23 s watchdog is unchanged. **The watch never sends that
  heartbeat**, so it can never keep an unattended laser lit.

### Wrist down

watchOS keeps the app in front for [two minutes by default](https://developer.apple.com/documentation/watchkit/taking-advantage-of-frontmost-app-state),
then returns to the clock. Setup tells the operator to raise Return to Clock for
this app. A watch face button opens the app; it never fires a command by itself.
None of Apple's [longer running sessions](https://developer.apple.com/documentation/watchkit/using-extended-runtime-sessions)
is meant for a remote, so the app does not use one.

## 5. Safety rules

| # | Rule | Proof |
|---|---|---|
| S1 | No remote command can arm or turn the laser on | A test sends every command, known and unknown, in all three states |
| S2 | No remote request touches the console heartbeat | A test holds a remote session open and sees the watchdog trip on time |
| S3 | Blackout and Disarm are never rate limited, delayed or refused for being old | Flood test and 60 s old stop test |
| S4 | A cue, GO or level change older than 2 s is dropped | Delayed delivery test. A tap held up in a queue must not fire later |
| S5 | An unpaired device can do nothing, including Blackout | Every route tested with no key and a wrong key |
| S6 | The normal console stays on this computer only | Its Host and Origin checks and 127.0.0.1 address do not change |
| S7 | The output filter, zones, dimmer cap, hardware lock and USB rules are untouched | Existing tests pass unchanged |
| S8 | Every remote command is in the session log with the watch's name | Log test |

S5 differs from the console on purpose. `/api/blackout` and `/api/disarm` skip
the security checks today because only this computer can reach them. On a network,
that would let anyone kill a show.

S2 needs care: `arm_step` and `laser_on_by` in `src/server.rs` both refresh the
heartbeat. That is one more reason the remote does not call them.

## 6. Pairing and trust

The remote is **off by default**. Setup › Inputs › Watch turns it on, picks the
network and lists paired phones.

1. Choose **Add a watch**. The console shows a QR code for 2 minutes. It works once.
2. Scan it with the phone app. The first time, iOS asks to allow local network use.
   This has to happen in the phone app, because [iOS refuses it silently in the
   background](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).
3. The console shows the new phone by name. **Remove** cuts it off at once.

The QR code carries a one-time secret that never crosses the network. Phone and
engine each make the same device key from it. The phone keeps it in the Keychain.
The engine keeps it in the user data folder, readable by that user only. Keys
never appear in logs, problem reports or any API answer.

Every request and answer is signed with that key (HMAC SHA-256), so a stranger
cannot send commands or fake a "laser is off" answer. Traffic is **signed, not
encrypted**: someone on the same Wi-Fi could read cue names and state. They could
also record a Blackout and play it back, which can only make the laser dark.

## 7. Protocol v1

A separate listener in a new `src/remote.rs`, port 8790, on the chosen network
address only. It serves nothing else: no console, files or existing `/api` routes.

| Request | Purpose |
|---|---|
| `POST /remote/v1/pair` | Trade the one-time secret for a device key |
| `POST /remote/v1/hello` | Engine run id, engine clock, protocol version, pads |
| `POST /remote/v1/status` | Current state |
| `POST /remote/v1/command` | One command, answered with the new state |

```json
{ "v": 1, "device": "d3f1", "run": "5a21c0", "seq": 118, "at": 904211,
  "nonce": "8f1e2d3c4b5a6978", "cmd": { "type": "cue", "id": 3 } }
```

- The signature goes in the `X-Laser-Signature` header. It covers the path and the
  body; an answer's covers the request's signature too, so an old "laser is off"
  cannot be played back. `nonce` makes every request different.
  [Signed examples](../../remotes/protocol/samples.json).
- `cmd.type` is `blackout`, `disarm`, `cue`, `go` or `level` (0 to 1). Anything else
  is refused.
- `at` is when the watch was tapped, on the engine's clock. The watch works it out
  from the last answer it got.
- `seq` only goes up. A repeat is refused, except for stops, which always run.
- `run` changes when the engine restarts. A cue for the old run is refused; a stop
  still works. A stop also moves `seq` on, so a cue held up behind it cannot fire
  after it.

**Status** carries: output state, simulator or cube, cube connected, cube output
flag, hardware locked, mode, Blind on, dimmer, effective dimmer, active cue,
timeline position and next cue, faults, pad list version. It must not reuse
`build_state_response`, which builds a laser frame on each call. The watch asks
once a second while its screen is on, and never otherwise.

**Limits:** 8 connections, 4 KB a request, 2 s read timeout, 8 paired phones. Cue
and level use the same rates as OSC (20 and 60 a second). The watch sends at most
10 level changes a second and always sends the last one.

## 8. What gets built where

| Part | Place | Made with |
|---|---|---|
| Listener, pairing, commands, status | `src/remote.rs`, new event source `Remote` | Rust. HMAC on top of the existing `src/sha256.rs`; `getrandom`, already in the build, makes the keys |
| Setup › Inputs › Watch page and QR code | `src/ui` | Existing console style; small QR encoder kept in the repo |
| Test client | `scripts/remote_client.js` | Runs every command without a watch, also in CI |
| Shared message examples | `remotes/protocol` | One set of signed samples all three code bases must pass |
| iPhone and Apple Watch apps | `remotes/apple` | SwiftUI, WatchConnectivity, watchOS 11 and up |
| Android and Wear OS apps | `remotes/wear` | Kotlin, Compose, Data Layer |

Two native apps, not one shared one: each is small, and crown, haptics and double
tap are the product. The protocol and its samples are what they share.

The phone app does four things: pair, show the link, forget a computer, and explain
Return to Clock.

[Double tap](https://developer.apple.com/documentation/watchos-apps/enabling-double-tap)
needs watchOS 11 and a watch with the gesture (Series 9, Ultra 2 or later). Older
watches use the button.

### Wear OS

Same pages, rules and protocol. The bezel or crown sets the level. It needs an
Android phone: as of 11 December 2026 Wear OS watches have [no official iPhone
support](https://www.androidauthority.com/galaxy-watch-iphone-support-3745594/).
It starts after the Apple version passes step 3.

## 9. Build order

| Step | What | Done when |
|---|---|---|
| 1 | Engine listener, pairing, Setup page, test client | S1 to S8 pass in `cargo test`; the test client pairs and runs every command on the simulator; console tests stay green |
| 2 | iPhone and watch apps with status and Blackout only | On a real watch with the phone locked in a pocket, 200 Blackouts: 95% reach the engine within 500 ms, 99% within 1 s, and every miss shows the E-stop screen |
| 3 | Cues, GO, Level, Disarm, double tap | Every row of section 1 works on a real watch against the simulator, in Live, Forge and Blind |
| 4 | Wear OS | Steps 2 and 3 repeated on a real Wear OS watch |
| 5 | On the cube | Dave's go for that session. Blackout from the watch, seen on camera, with the keys and E-stop in hand |

Step 2 is the risk. The latency numbers are targets; nobody has measured them. If a
locked phone misses them, stop and bring the numbers to Dave before step 3.

Fault tests in steps 2 and 3: phone app killed, phone off Wi-Fi, engine restarted,
computer asleep, watch out of range, wrist down mid tap, two watches at once, computer
address changed.

## 10. Decisions for Dave

| # | Question | Recommended | If unanswered |
|---|---|---|---|
| W1 | May the watch turn the laser on? | **Decided 2026-12-28: no.** Arm and Laser on stay at the console, as with OSC, MIDI and DMX today | Closed |
| W2 | Pay for the Apple Developer Program (99 USD a year)? | Yes, before step 3. A free account works, but [the app stops after 7 days](https://developer.apple.com/support/compare-memberships/) until it is rebuilt | Steps 1 and 2 use the free account |
| W3 | Which watch and iPhone do you have? | Needed before step 2. Anything on watchOS 11 or later works | Step 1 goes ahead |

The other choice for W1 is **Relight only**: a 2 s hold on the watch turns the laser
back on, but only when the console is already armed and its heartbeat is live. It
would be one new command behind the same checks, and S1 would change to "cannot arm".
The case against it: the person at the watch may not be the one who can see that the
area is clear, and a tap on a wrist is easier to make by accident than a click.

This spec covers paired watches only. OSC from other computers
([N2](menu-system-v1.md#10-open-for-dave)) stays open.

## 11. Not known yet

As of 2026-12-28 the iPhone and watch apps exist (`remotes/apple`, all of steps 2 and
3 in code). GitHub runs them in a paired iPhone and watch simulator, where a Blackout
from the watch app reaches the engine and an unanswered one ends on the E-stop screen.
The "done when" of steps 2 and 3 needs a real watch and is still open.

- Real tap to engine time with a locked iPhone. Step 2 measures it.
- Whether a watch can reach the engine without the phone. Tested in step 2 as a side
  check; nothing depends on it.
- Whether Windows Firewall lets the phone in without a prompt. The Setup page must
  say what to click if it does not.
