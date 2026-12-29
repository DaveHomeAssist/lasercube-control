---
title: Preview recorder for Laser Live
version: 1
date: 2026-12-29
status: proposed, nothing built
source: written in the repo (Dave, project chat 2026-12-20 01:04 UTC, "with the other nine", item 9 of that list)
---

# Preview recorder for Laser Live v1

Record what the laser would draw and save it as an MP4 or a GIF, so a show can
be watched, sent or posted with no laser in the room.

![Preview recorder](../../prototypes/show-tools-v1/preview-recorder.png)

[Open the drawing](../../prototypes/show-tools-v1/index.html#rec). It is not
connected to anything.

## 1. What is there today

Checked on main `4840d97`, 2026-12-29.

| Piece | State |
|---|---|
| Recording or exporting the preview | ⚪ None |
| The last frame sent, kept for the Live view (`record_output`) | 🟢 Built, one frame only |
| The next cue drawn while dark, through a copy of the output filter (`next_preview`) | 🟢 Built |
| Files saved from the page to Downloads (shows, logs, fixtures) | 🟢 Built |
| The 60 second flight recorder | 🟢 Built, but it keeps numbers and events, not pictures |

## 2. How it works for the operator

**Record** is a button on the preview, and **Record preview…** is in the Media
menu. Both open the panel in the drawing, over the side column.

1. Choose **The look** or **The output**.
2. Press **Record**. The preview shows a red light, "Recording" and the time.
   The Record button becomes **Stop**.
3. Run the cues or the timeline as usual.
4. Press **Stop**, trim the ends, choose MP4 or GIF, press **Save**.

| Choice | What is in the file |
|---|---|
| **The look** (default) | The active cue at full level, laser on or off. Fades, effects, zones, masks and geometry are in it. The dimmer and blackouts are not |
| **The output** | Exactly what was sent. Dark when it was dark, dim when it was dim |

- **Stop at the end of the timeline** shows when the show has a timeline. It is
  off by default. Recording does not press Play: the operator does.
- The last recording stays until the next one, or until Laser Live closes, so
  the same take can be saved as an MP4 and a GIF.
- The file has the beam on black, zoomed to the keep-in zone. No grid, zone
  lines, labels or buttons.
- Files are named `laser-live-2026-12-29-1432.mp4`.

## 3. Formats

| | MP4 | GIF |
|---|---|---|
| Good for | Watching, sending, posting | A short loop in a chat or a page |
| Shape | Square, 720 or 1080 | Square, 360 or 480 |
| Rate | 30 a second | 25 a second. GIF counts in hundredths of a second, so 30 is not possible |
| Longest | 10 minutes | 15 seconds |
| Sound | None | None |
| Colors | Full | 256 a frame, so the glow is slightly banded |

## 4. Design

```
engine tick ─► copy of the frame ─► recorder thread ─► output filter copy ─► temp file
                                                                              │
page worker ◄── GET /api/recording/frames ◄───────────────────────────────────┘
     └► same beam drawing as the preview ─► H.264 or GIF ─► Downloads
```

| Part | Where | Notes |
|---|---|---|
| Capture | New `src/recorder.rs` | 30 frames a second with their times. The engine tick only offers a copy to a short queue. If the queue is full the frame is dropped and counted, never waited for |
| Filter | The recorder's own copy of the output filter | Same method as `next_preview`: it drives nothing and does not touch the live counters |
| Store | A temp file, 8 bytes a point | About 7 MB a minute at 500 points a frame. Stops at 10 minutes or 512 MB. Deleted at the next recording and at start |
| Drawing | One function shared by the preview and the export, moved out of `drawScope` | So the file cannot drift from what the preview shows |
| Encoding | A worker in the page, off the main thread | The main thread sends the heartbeat. T273 showed that heavy work there can trip the watchdog |

**Why the engine records, and not the page.** The page asks for the state now
and then and skips frames when busy. Recording the screen would lose motion and
stop when the window is hidden.

**Why not the browser's own recorder.** `MediaRecorder` can write MP4, but only
in real time, and [files from Chrome and Safari carry no duration](https://blog.addpipe.com/duration-in-mp4-files-produced-by-chrome-safari/):
Windows Media Player cannot seek in them. `VideoEncoder` encodes frame by frame
and is in [Safari 16.4 and Edge 94 and later](https://caniuse.com/mdn-api_videoencoder).

| Checked 2026-12-29 | Result |
|---|---|
| `VideoEncoder` on the console's own page, H.264 at 1080 x 1080, 30 a second, in this repo's test Chromium | 🟢 Supported |
| The same in the packaged Mac and Windows apps | ⚪ Not checked. This is step 0 |

If a computer has no H.264 encoder, MP4 is disabled with the reason and GIF
still works. No FFmpeg is added.

### Routes

| Route | Does |
|---|---|
| `POST /api/recording` | `start` with `look` or `output`, `stop`, `discard` |
| `GET /api/recording` | State, length, frames, dropped frames, size |
| `GET /api/recording/frames?first=&count=` | Frames for the export |

Same Host, Origin and JSON checks as the other routes. None can arm, light,
fire a cue or move the timeline.

## 5. Rules

1. Recording and saving change nothing about the output, the cue, the timeline
   or the show file.
2. The show comes first. With a cube connected and armed or lit, saving waits
   and says "Saves when the laser is off". **Save now** overrides it.
3. The safety bar stays in reach the whole time. Space and Esc stay Blackout and
   do not stop the recording.
4. Live only. Changing to Forge stops the recording and keeps it.
5. In Blind, the live show is recorded, never the staged edits.
6. An engine restart ends a recording, and the page says so. A half written file
   is not offered.
7. Nothing leaves the computer. The file holds no name, path or machine detail.
8. A recording is not evidence of light. **The output** shows what was sent, not
   what came out of the cube, and neither choice is used by any safety check.

## 6. Build order

| Step | What | Done when |
|---|---|---|
| 0 | A one page test in the packaged Mac and Windows apps: encode 10 s, save it, open it | MP4 confirmed or dropped for each system |
| 1 | Capture, store and routes | Section 7, rows 1 to 5 in `cargo test` |
| 2 | Shared beam drawing, the panel, GIF | `node scripts/recorder_acceptance.js`, rows 6 to 10 |
| 3 | MP4 | Row 11, and a file from each packaged app plays in QuickTime and in Windows Media Player |

## 7. Acceptance

| # | Check |
|---|---|
| 1 | With recording on, the engine tick stays inside its budget, and a stalled recorder thread drops frames without delaying it |
| 2 | The look, recorded disarmed and recorded lit at a 10% dimmer, gives the same points |
| 3 | The output has empty frames for a Blackout, starting at the same tick |
| 4 | Masked and out of zone points are dark in both choices |
| 5 | Limits stop the recording cleanly and keep it. No route arms or lights |
| 6 | A cue change at 2.0 s is at 2.0 s in the file, within one frame |
| 7 | Length and frame count match the trimmed part. No frame repeated or left out, checked with the frame number test pattern from the video studio |
| 8 | A 10 minute export in Chromium and WebKit: the oldest heartbeat stays under half the watchdog limit |
| 9 | GIF loops without end and reads back at the right size and speed |
| 10 | Both themes, 1440, 1920 and phone, no page scroll |
| 11 | MP4 has a duration, can be searched, and plays outside the browser |

## 8. Left out

- Sound. Laser Live does not play the show's audio.
- Making a file of a whole timeline faster than real time. It needs the engine
  to run on a made up clock. The frame file and export stay as they are if it is
  added.
- Recording the room camera, and saving back as `.ild`.

## 9. Open for Dave

| # | Question | Recommended | If unanswered |
|---|---|---|---|
| RC1 | Add two small libraries to the page: [Mediabunny](https://mediabunny.dev/guide/introduction) (MPL-2.0) to write MP4 and [gifenc](https://www.npmjs.com/package/gifenc) (MIT) to write GIF? | Yes. No other packages come with them at run time. MPL-2.0 asks us to keep its notice and publish changes to its own files only. They are stored in the repo, so nothing is fetched while running | Steps 0 and 1 can go ahead without them |
