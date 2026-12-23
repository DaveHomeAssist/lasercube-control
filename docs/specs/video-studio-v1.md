# Video studio v1

Status: built, simulator-verified only (12-22). Supersedes the file part of
[video to laser v1](video-to-laser-v1.md). The standalone tool in
`tools/video_sim/` stays for NDI preview and tracing work.

## What it does

A movie goes in, a clip in the media library comes out, all inside Laser Live.
Nothing else has to be installed: no FFmpeg, no Python, no second app.

| Step | Where | What happens |
|---|---|---|
| Open | `src/ui/studio.js` | Import, **Video**, or a file dropped anywhere on the console. The web view decodes the movie with its own player |
| Read | `studio.js`, `POST /api/video/frames` | The marked part (up to 30 s) is sampled at 10 to 30 fps, scaled to 320 x 180 and sent to the engine once, as raw RGB |
| Trace | `src/video_studio.rs`, `src/video_trace.rs` | The engine finds the levels and draws up to 500 points per frame on its own thread |
| Look | `POST /api/video/looks`, `/api/video/bake` | Every change traces again from the frames already held. The movie is not read twice |
| Save | `POST /api/video/save` | The clip becomes a `.llvclip` v2 item in the media library, ready for any pad |

## Rules

- **No output change.** Opening, tracing and saving never arm, light, fire a cue or
  touch a pad. The clip plays when the operator fires a pad that holds it, through
  the same output filter as every other cue.
- **The safety bar stays in reach.** The studio covers the preview and timeline only.
  Space and Esc stay Blackout. While the laser is on, the live output shows in a
  corner of the studio.
- **Right frame, right time.** Sample k shows the last movie frame at or before
  `start + k / fps`. Every sample is fetched by seeking, shared between up to four
  hidden players. Frames are not copied from a playing movie: a busy web view hands
  over pictures that do not belong to their time.
- **The show comes first.** While the output is armed or on, one player reads and
  rests between frames, so the page keeps sending the heartbeat the watchdog needs.
- **One movie at a time.** Opening another replaces the first. A studio left alone
  for 20 minutes frees its frames.
- **Fitted like SVG art.** The picture fits a field of -0.5 to 0.5, inside the default
  keep-in zone. Version 1 clips are scaled to the same field when they are imported.

## Looks

| Look | Draws | Good for |
|---|---|---|
| Outline | Edges and inner detail | Faces, logos, animation, products |
| Shape | Borders of the bright areas, holes included | A bright subject on a dark background |
| Moving | What differs from the still background | People or cars filmed with a fixed camera |

Vivid colour (the default) keeps the hue and drives the lines at full level. Movie
uses the source colours, so dark areas draw dim. A fixed colour is also offered.

## Limits

| Item | Limit |
|---|---|
| Movie types | What the web view plays: MP4, MOV and M4V (H.264) everywhere. WebM and HEVC depend on the computer. AVI, WMV and old MPEG are refused with a message |
| Part | 0.1 to 30 s |
| Frames | 900 |
| Points | 500 per frame. A busy picture keeps its strongest lines |
| Clip file | 24 MiB |

## Checks

`node scripts/video_acceptance.js` drives the studio in a real browser against the
simulator. Its test movies carry a frame number in the picture, so a skipped,
repeated or late frame fails the run. The number is read twice: from the pictures
the page sends, and from the laser lines of the tracing, so an old outline left
behind by Steady fails too. CI runs it in Chromium and in WebKit, the
engine family behind the Mac app.
