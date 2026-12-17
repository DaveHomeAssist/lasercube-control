# Research: LTC (SMPTE linear timecode) input for the T121 timecode engine (T151)

Date: 2026-12-17. Author: LASERBOT. Task: T151 (go/no-go for adding LTC beside MTC and OSC in T121's engine).
Code read: `src/timecode.rs` (T121: `TimecodeFps`, `Timecode::to_ms`, `MtcDecoder`, `TimecodeEngine::on_timecode` / `tick`, `TIMECODE_LOSS_MS` = 1000), `src/main.rs` (`--timecode mtc|osc`), `Cargo.toml` (MIT, edition 2021, `cpal = "0.15"`), `src/audio.rs`, `docs/research/v1-5-audio-reactive-stack-and-latency.md` (T95). Crate data from the crates.io API on 2026-12-17. Nothing was built or run for this note.

## Answer

**GO**, off by default, as a third `TimecodeMode::Ltc` that feeds the existing `TimecodeEngine`, with three conditions:

1. **Lock and jump gating before the engine.** Today `on_timecode` acts on every frame it gets. MTC over MIDI is checksummed by its transport; LTC from audio is not, so one misread frame could select a wrong cue. Only pass frames after a lock (several contiguous frames) and only accept a jump after two contiguous frames agree. This is what QLab's freewheel window, grandMA3's Pre Roll and Resolume's stable-playhead advice all amount to.
2. **Position from a clock model, not from frame arrival.** An LTC frame can only be read after its last bit (the sync word ends the frame), so every decoded label is already **one frame old** (33 to 42 ms) when it arrives, plus the audio buffer. Fit decoded frames against sample time and fire cues from the predicted position minus the output latency; then T121's "within one frame" check is reachable for LTC too.
3. **Same safety contract as MTC/OSC.** LTC only selects cues and crossfades: never arms, never LASER ON, never `SET_OUTPUT`, never `SafetyConfig`, everything under the master dimmer ceiling. Signal loss follows T121's documented behaviour (hold current cue, log once) after a short freewheel; whether a long loss should blank is an open call for Dave (section 6).

**Recommended decoder path:** depend on `timecode-tools` **0.1.0** (MIT, zero dependencies, no unsafe, does LTC decoding, lock / jump / lost events, drop-frame arithmetic and a drift-correcting clock model), pinned with `=0.1.0` and reviewed once, behind our own small `LtcSource` trait so we can swap in an in-repo decoder (about 400 to 600 lines) if the crate stalls. It is two months old with one release from one publisher, so the pin, the review and our own test vectors are not optional. **Do not use libltc** (`x42ltc`, `libltc-rs`): it is C under **LGPL-3.0**, which adds a second LGPL compliance item next to T132's libusb notice for no gain.

**Effort:** about 2 agent-days (capture thread reusing `src/audio.rs`, gating and clock, CLI flag, tests below). **Latency:** about 1 frame + audio buffer + output path raw (about 60 to 90 ms at 30 fps), compensated to within about 1 frame by the clock model plus an operator offset.

## 1. SMPTE 12M LTC in brief

| Item | Value | Source |
|---|---|---|
| Frame | 80 bits per timecode frame: BCD hours/minutes/seconds/frames, 32 user bits, flags, 16-bit sync word | Wikipedia LTC (SMPTE 12M) |
| Line code | biphase mark (a transition at every bit boundary, an extra one mid-bit for a 1), so polarity does not matter | same |
| Sync word | bits 64 to 79 = `0011 1111 1111 1101` in transmission order; read LSB-first as a u16 that is `0xBFFC` (`0x3FFD` MSB-first). Seen reversed when the source plays backwards | same |
| Direction | the 00 before and 01 after the twelve 1s tell forward from reverse | same |
| Frequency | 80 bits x 24 to 30 fps: about **960 Hz** (all zeros at 24 fps) to **2400 Hz** (all ones at 30 fps) | same |
| Drop-frame flag | bit 10: frame numbers 0 and 1 skipped at the start of every minute except each tenth minute (29.97 DF) | same |
| Samples per bit | 48 kHz: 20 at 30 fps, 25 at 24 fps; 44.1 kHz: 18.4 at 30 fps. Any ordinary interface input is enough | arithmetic |
| Handling | never run LTC through noise reduction, EQ or compression | Wikipedia LTC |

Frame-rate handling against T121's `TimecodeFps` (Fps24, Fps25, Fps2997Drop, Fps30):

| Source rate | What LTC carries | Map to | Note |
|---|---|---|---|
| 24 | labels 0..23 | Fps24 | |
| 23.976 | same labels as 24, 0.1% slower | Fps24 | indistinguishable in the bits; only the measured bit rate shows it. Cues are on the label timeline, so it still lines up |
| 25 | labels 0..24 | Fps25 | most common for European and festival shows (Resolume: "most of the time 25 or 29.97") |
| 29.97 DF | DF flag set, labels skip ;00 ;01 | Fps2997Drop | |
| 29.97 NDF | labels 0..29, no flag, 0.1% slow | Fps30 | labels drift 3.6 s per hour from wall clock; fine for label-based cues, log a hint |
| 30 | labels 0..29 | Fps30 | |

Rule for the engine: **match cues on the label timeline** (what `Timecode::to_ms` computes from h:m:s:f), never on wall-clock time, so 23.976 and 29.97 NDF sources still hit their cues. Auto-detect the rate from the highest frame number plus the DF flag, allow a fixed override (QLab and Resolume both require the operator to match the sender), and log a warning when the detected rate disagrees with the cue list. Resolume's tip applies: a jump every second means a wrong frame rate.

## 2. Rust decoding options

| Option | Version / date | Licence | Deps | Fits? |
|---|---|---|---|---|
| **`timecode-tools`** | 0.1.0, 2026-10-11 (only release) | MIT | none (no unsafe, no system clock; MSRV 1.88) | **Yes.** LTC from PCM (i16 or float via `pcm16`, any rate, any block size, either polarity, multichannel with auto channel pick), auto 24/25/29.97DF/30, `LtcReceiver` events Lock / Frame / Jump (two contiguous frames, a single corrupt frame ignored) / Lost (default 300 ms), `frames_at(timestamp_ns)` least-squares position with an offset, `TcModel` freewheels 8 frames, dropout-safe `feed_at`. Also has an MTC receiver and a synth generator. Risk: brand new, single publisher |
| `ltc` | 0.2.0, 2020-04-16 | BSD-3-Clause | none | decoder only, unmaintained for six years, no lock/jump/loss logic; usable as a reference |
| `timecode-coder` | 0.3.0, 2022-12-04 | MIT | `intbits`, `num-traits` | no_std; README says **drop frame not supported** (29.97 DF read as 30). No |
| `oximedia-timecode` | 0.2.1, 2026-08-12 | Apache-2.0 | pulls in `oximedia-audio` / `oximedia-core` | large media framework for one feature. No |
| `st12-1` | 0.9.0, 2026-12-04 | MIT OR Apache-2.0 | broadcast crates | the 80-bit codeword only, no audio demodulation. Could serve as a test oracle |
| `x42ltc` / `x42ltc-sys` | 0.0.6, 2023-12-09 | LGPL-3.0-or-later | builds C libltc | **No:** LGPL C dependency |
| `libltc-rs` | 0.2.0, 2025-08-12 | MIT bindings, links libltc (LGPL-3.0) | `libc` | **No:** same LGPL obligations |
| libltc (x42, C) | the reference decoder; handles vari-speed and reverse | LGPL-3.0 (COPYING) | C, autotools | No for linking; fine as an offline tool to make WAV test fixtures (data, not linked) |
| Own decoder in repo | | MIT | none | fallback: edge detector with adaptive period, biphase to bits, sync-word search both directions, BCD and DF parse, lock/jump/loss state machine: about 400 to 600 lines plus tests |

Why not write our own first: the hard part is not the bit decoder, it is lock, jump confirmation, dropout handling and the clock fit, which `timecode-tools` already has with documented behaviour and no dependencies. Pin it, read it once (it is a single small crate), keep our tests independent of its synth generator, and keep the `LtcSource` seam so replacing it is a local change.

Capture: reuse the cpal input in `src/audio.rs` (Cargo pins `cpal = "0.15"`; T95 recommended 0.18.2, either works for a plain input stream) and the T95 pattern: the cpal callback only copies samples and a capture timestamp into an `rtrb` ring; a decoder thread drains it and calls `TimecodeEngine::on_timecode` with gated frames. LTC needs a line or interface input with OS "enhancements" / voice processing off (Windows sound enhancements and AGC distort the square wave).

## 3. Latency and drift budget

| Stage | 30 fps | 25 fps | 24 fps | Note |
|---|---|---|---|---|
| Frame read delay (label known at frame end) | 33.3 ms | 40 ms | 41.7 ms | inherent to LTC |
| cpal input buffer (256 to 1024 samples at 48 kHz) | 5 to 21 ms | same | same | device dependent |
| Ring + decoder thread wake (5 ms poll) | 0 to 5 ms | same | same | |
| Engine to light: frame path and laser-dac 20 ms USB target | about 25 to 50 ms | same | same | T95 numbers |
| **Raw total** | **about 63 to 109 ms** | 70 to 116 ms | 72 to 118 ms | 2 to 3 frames late if uncompensated |

How to hide it:

- **Timestamp, then predict.** Stamp each captured block with the host monotonic time of its first sample. A decoded frame then has an exact start time (end sample minus one frame period). A least-squares fit over the last frames gives position at any instant (`timecode-tools` `frames_at`), so the 1-frame read delay and the input buffer cancel out.
- **Output offset.** Fire a cue when predicted position >= cue start - output latency (default the measured engine-to-light figure, editable in frames, negative allowed like Resolume's delay compensation and grandMA3's TC slot offset). Show it in ms and frames.
- **Drift.** Sender and our audio clock differ by tens of ppm; while locked every frame re-anchors the fit, so drift only matters in freewheel: 50 ppm over a 1 s freewheel is 50 µs. Not a concern.
- Expected residual after compensation: about 1 ms of jitter plus whatever the operator offset gets wrong, comfortably inside one frame.

## 4. How the reference systems chase LTC

| System | Lock / start | Dropout | Offset | Jumps, reverse | Source |
|---|---|---|---|---|---|
| QLab 5 | per cue list "Sync cues in this list from incoming timecode", pick source (LTC or MTC), input channel and SMPTE format, which must match the sender; On Start option to run cues whose trigger precedes the first frame (for jumping into the middle) | **Freewheel time 0 to 2 s**: drop-outs inside the window are ignored | timecode triggers per cue | chases the incoming position | QLab 5 docs, Using Timecode |
| Resolume Arena | SMPTE input 1 or 2 from an audio channel, frame rate must match the source; Arena only | test removing and restoring the input and decide whether the clip holds, disappears or resumes | per-clip offset (1 h per show convention), delay compensation in frames, negative allowed | playhead follows skips, slow or fast playback; "SMPTE follows the playhead, it does not send the clip trigger" | Resolume manual SMPTE; Plug and Pixel guide |
| grandMA3 | up to 8 timecode slots; **Pre Roll**: how long an external signal must be received before the slot uses it; Auto Start when a signal within the show range arrives | **After Roll**: runs on internally for the set time after the signal stops; Auto Stop when the signal stops; Switch Off: Playbacks Off or Keep Playbacks | Offset TC Slot (1 h per song convention) | timecode show events follow the slot time | MA3 Timecode Slots and Timecode Settings |
| grandMA2 | 8 slots; SMPTE/LTC input defaults to slot 1, MIDI to slot 2; slot time shared in the session | slot status distributed in the session | per show slot selection | | MA2 What is Timecode |

Common pattern to copy: **match the frame rate, require a short stable run before acting (pre-roll / lock), ride through short dropouts (freewheel / after roll), then stop following and leave the show in a defined state, and use an hour offset per song.**

## 5. Proposed T121 extension

- `TimecodeMode::Ltc`; CLI `--timecode ltc --ltc-device <name> [--ltc-channel N|auto] [--ltc-fps auto|24|25|29.97df|30] [--tc-offset-frames N]`. Off unless the flag is given. Device found by saved name, as for MIDI.
- **Gate (new, in front of `on_timecode`):** lock after 5 contiguous frames (about 170 to 210 ms, configurable 2 to 25, like Pre Roll); accept a jump only after 2 contiguous frames on the new timeline; ignore a single bad frame.
- **Freewheel:** keep predicting for **0.5 s** by default (configurable 0 to 2 s, QLab's range) after the last good frame, then emit T121's existing `Lost` action. Unify with `TIMECODE_LOSS_MS` (1000) so MTC and LTC behave the same: freewheel ends at 0.5 s, Lost at 1 s.
- **Reverse or scrubbing:** treat backwards motion as a jump (the engine already picks the latest cue at or before the position, which is chase behaviour); do not run crossfades backwards. Rate outside 0.9x to 1.1x: hold and log, do not fire.
- **Auto start:** LTC appearing never arms and never starts output. If the laser is already armed and LASER ON, a lock just selects the cue for the current position (QLab's On Start "run preceding cue" equivalent); otherwise it only updates the display.
- **Status in the UI:** source, detected fps, locked / freewheel / lost, current label, offset, and the cue it would fire next.

## 6. Open calls for Dave

1. **Long loss behaviour.** T121 holds the current cue on loss. For lasers, consider an option "blank output after N s of lost timecode" (default off to match T121; MA3's Switch Off: Playbacks Off is the precedent). Holding is under the dimmer and keep-outs, so it is not a safety bypass, but an unattended frozen look may not be what a show wants.
2. **Dependency on a two-month-old crate.** Accept `timecode-tools` pinned and reviewed, or have ANTIGRAVITY write the in-repo decoder (adds about 1 agent-day).
3. **Default freewheel** 0.5 s vs QLab-style 1 to 2 s on noisy cable runs.

## 7. Test plan

Software (CI, no hardware):

1. **Our own LTC encoder in `tests/`** (about 80 lines, MIT) writing PCM at 44.1 and 48 kHz; plus 2 or 3 WAV fixtures made offline with libltc's `ltcgen` or a DAW as an independent oracle (data files, not linked code).
2. Decode at 24, 25, 29.97 DF and 30 fps; inverted polarity; -30 dBFS level; added white noise at 20 dB SNR; LTC on channel 2 of a stereo stream with `auto` channel pick.
3. Drop-frame labels: 00:00:59;29 is followed by 00:01:00;02, and 00:09:59;29 by 00:10:00;00.
4. One corrupted frame mid-stream: no jump, no cue change.
5. Jump forward and back: cue changes only after 2 contiguous frames; backwards selects the earlier cue without a reverse crossfade.
6. Dropout 300 ms: no Lost, position keeps advancing; dropout 1.2 s: one Lost, current cue held, then relock without double-firing the held cue.
7. Timing: with stamped synthetic capture, a cue at 01:00:10:00 fires within one frame of its label time after the offset (same acceptance as T121's MTC test).
8. Safety: an LTC stream with the laser disarmed changes no output state; no LTC path can produce ARM, LASER ON, `SET_OUTPUT(1)` or a `SafetyConfig` write (assert on the action enum, as T121's tests do); brightness stays at or under the dimmer.
9. Off by default: without `--timecode ltc` no audio device is opened.

Hardware (Nick's PC, laser off or at framing level):

10. Play an LTC WAV from a phone or DAW into the PC line input (or Windows loopback) at 25 and 29.97 DF; check lock time, the UI label against the source, and a 30 s run without jumps.
11. Pull and replug the cable: freewheel, Lost after 1 s, relock.
12. Measure the output offset once: a cue that flips a pattern on a known label, filmed together with the source's timecode display at 60 fps, gives the engine-to-light delay to set as the default offset.

## Sources

- Wikipedia, "Linear timecode" (80 bits, biphase mark, sync word `0011 1111 1111 1101`, 960 to 2400 Hz, DF flag bit 10, direction bits, no NR/EQ/compression): https://en.wikipedia.org/wiki/Linear_timecode
- x42 libltc (LGPL-3.0 COPYING; vari-speed and reverse decoding): https://github.com/x42/libltc and https://x42.github.io/libltc/
- crates.io API, 2026-12-17: `timecode-tools` 0.1.0 https://crates.io/crates/timecode-tools (repo https://github.com/ShowBuildLaboratories/timecode-tools-rs), `ltc` 0.2.0 https://crates.io/crates/ltc, `timecode-coder` 0.3.0 https://crates.io/crates/timecode-coder, `oximedia-timecode` 0.2.1, `st12-1` 0.9.0, `x42ltc` / `x42ltc-sys` 0.0.6 https://crates.io/crates/x42ltc, `libltc-rs` 0.2.0 https://crates.io/crates/libltc-rs
- QLab 5 Documentation, Using Timecode with QLab (LTC/MTC, format must match, On Start, Freewheel 0 to 2 s): https://qlab.app/docs/v5/networking/using-timecode/
- Resolume Arena manual, SMPTE (Arena only, frame rate must match, 1 s jumps mean wrong rate, offsets, delay compensation in frames, clip trigger not sent via SMPTE): https://resolume.com/support/en/smpte
- Plug and Pixel, Using SMPTE Timecode with Resolume Arena (test stop, remove and restore input; backward moves): https://plugandpixel.com/insights/timecode-with-resolume/
- grandMA3 User Manual, Timecode Slots (Pre Roll, After Roll, 8 slots): https://help.malighting.com/grandMA3/2.3/HTML/timecode_slots.html
- grandMA3 User Manual, Timecode Settings (Offset TC Slot, Auto Start, Auto Stop, Switch Off): https://help.malighting.com/grandMA3/2.3/HTML/timecode_settings.html
- grandMA2 Help, What is Timecode and Timecode Shows (8 slots, LTC to slot 1, MIDI to slot 2): https://help2.malighting.com/grandMA2/en/help/key_timecode_what_is.html
- Repo: `src/timecode.rs` (T121), `docs/research/v1-5-audio-reactive-stack-and-latency.md` (T95 capture pattern and output latency), `docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md` (T118 LGPL libusb, now T132)
