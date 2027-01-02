# Review of the ILDA export (T289)

Reviewed: commit `99f4581` (T287), on `04626e7`, 2027-01-02. Simulator on Linux only.
The reviewer did not write the export.

**Result.** The `.ild` bytes follow the ILDA spec. No fault was found in the writer, the
HTTP route or the output path. Six faults were found around the file: four in how the
native app names and writes it, two in the studio page. All six are fixed, each with a
test that failed first.

## Findings

| # | Rank | Finding | Status |
|---|---|---|---|
| 1 | Real fault | The unfinished file was opened with a plain create. A link or file already at that name was written through, so another file could be overwritten | Fixed, `shell/src/save.rs`. Test `the_unfinished_file_never_writes_through_a_link` |
| 2 | Real fault | The unfinished file's name was longer than the picked one. A legal name near the 255 limit failed with "File name too long" | Fixed. Test `the_longest_name_a_folder_takes_can_be_written` |
| 3 | Real fault | Saving over a link replaced the link and left the file it points at old | Fixed: the file is replaced and the link stays. Test `replacing_a_link_writes_the_file_it_points_at` |
| 4 | Real fault | A clip named `CON`, `NUL` or `COM1` suggested a name Windows keeps for devices | Fixed: it suggests `_CON.ild`. Test `a_suggested_name_is_never_a_windows_device`. What the Windows save window did with the old name was not seen |
| 5 | Real fault | A movie name cut at 40 units could end in half an emoji. The engine refused it, so Export failed with "unexpected end of hex escape" | Fixed, `src/ui/studio.js`. Check in `scripts/video_acceptance.js`. Add to Clips sends the same name |
| 6 | Real fault | Export lost the keyboard focus: the button is disabled while it works, and focus fell to the page | Fixed: focus comes back unless it moved on. Check in `scripts/video_acceptance.js` |
| 7 | Likely | On Windows, `rfd` 0.18.0 turns any error of the save window into "no file", so the studio would say "Export cancelled" | Open. Read in the library's source, not seen |
| 8 | Likely | Quitting during the write can leave a small hidden `.lc-export-<pid>.part` beside the target. An older file stays whole | Open |
| 9 | Note | A replaced file gets fresh permissions, not those of the old file | Open |
| 10 | Note | The save window on a Mac hangs on the app's main window of that moment, which can be a popped-out panel | Open. Read in the library's source, not seen |
| 11 | Note | The result text of an export can appear after another movie was opened. It names its own file | Open |

## For Dave

- **Playback.** A Ping-pong clip exports its frames once, forward. The studio tells the
  operator about the speed but not about this. Say so in the note, or write the way back
  into the file as well? The spec page now lists it under what is lost.
- **Format.** Format 5 only. Programs that read only formats 0 and 1 cannot open it.

## What was checked

| Area | How | Result |
|---|---|---|
| Header, records, end section | `ilda_check.py` here: its own reader, written from the spec, over files from the real route | Reserved bytes 0, format 5, names printable ASCII with spaces, frames numbered from 0, right total, end section with 0 records and nothing after it |
| Place and direction | A red box at the top left and a blue one at the bottom right | Red at x < 0, y > 0. Blue at x > 0, y < 0. As the spec says |
| Rounding | Code, and the round trip test in `src/ilda.rs` | Scale 32767, rounded. The edges are -32767 and 32767. -32768 is never written. That is one step of 65535 |
| Color and blanking | The same reader, and the reader in `video_acceptance.js` | Blue, green, red. Dark points have bit 6 and color 0. Bit 7 only on the last point |
| Limits | Tests in `src/ilda.rs` | 65536 points or frames are refused. A clip has at most 900 frames of 500 points |
| Empty frames | Tests | One dark point, so the file does not end early |
| Longest clip | 900 frames, 444,611 points, debug build | `.ild` 3.6 MB in 1.3 s, `.llvclip` 11.5 MB in 0.6 s. Peak memory rose from 188 to 338 MB |
| Frame rate | Studio text | After an `.ild` export it says the file holds no speed and names the fps |
| Full disk | 1 MB disk, 4 MB file | "No space left on device", the old file whole, no leftovers |
| Cancel, write error, refused export | `video_acceptance.js` | Each says what happened. No file is asked for after a refusal |
| HTTP route | `ilda_check.py` | No Origin, a null Origin or a wrong Host: 403. Not JSON: 415. GET: 404. An extra `path` field: 400. The engine writes no file, so a caller has no path to give |
| Who can save in the app | Code | Only the main window's page, which stays on the console's address, and only to the picked place |
| Output | Both scripts, and the code | DISARMED with the same cue before and after. The export code has no way to arm or light |
| Themes and sizes | Contrast and layout in Chromium | Note text at least 5.8 to 1 in both themes. A 200 character path fits at 1440, 1280, 1024, 960 and 375 wide |

## Spec source

ILDA Image Data Transfer Format, revision 011, November 2014:
<https://www.ilda.com/resources/StandardsDocs/ILDA_IDTF14_rev011.pdf>, sections 3.1, 4.2,
5.1 and 5.2. It was read through a web reading tool that quotes and sums up the PDF. The
raw PDF could not be downloaded here.

## Still unchecked

- Opening an exported file in another laser program.
- The real save windows on Windows and macOS. The shell compiles for Windows; its save
  tests ran on Linux. The Mac build was not compiled here.
- Saving to network or cloud folders, and replacing a file another program has open.
- Firefox, WebKit and a screen reader.
