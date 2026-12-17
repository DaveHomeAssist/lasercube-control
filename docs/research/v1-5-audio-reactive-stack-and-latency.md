# Research: v1.5 DJ audio-reactive input, beat sync and latency budget (T95)

Date: 2026-12-17. Author: LASERBOT. Task: T95 (v1.5 research, ROADMAP section 4 "DJ Audio-Reactive Engine").
Code read: our `src/modulation.rs` (T46 seam), `src/server.rs` (`current_raw_frame`, `FEEDER_TICK`), `src/safety.rs` (`SafetyFilter::apply`, master dimmer), `src/usb_output.rs` (`FrameSessionConfig`), `docs/decisions/P1-P2-options.md`; `laser-dac` 0.14.2 `src/config.rs`; cpal CHANGELOG and `src/host/wasapi/device.rs` at tag v0.18.2. Crate versions and licences checked on crates.io on 2026-12-17. Nothing was built or run; the latency figures are computed from our code constants and cited platform numbers, not measured.

## Answer

- **Recommended stack (all MIT or Apache-2.0, pure Rust, no C build step):** `cpal` 0.18.2 for capture (mic, interface input, and system-audio loopback on both OSes), `rtrb` 0.4.1 as the wait-free audio-callback-to-analysis queue, `realfft` 3.5.1 for the FFT, our own ~300-line onset and tempo code (spectral flux + adaptive threshold for onsets, autocorrelation of the onset envelope for BPM), and `midir` 0.11.2 for MIDI clock in. Tap tempo is plain code.
- **Ableton Link is the one licence problem.** Ableton's Link SDK is dual GPLv2+ / proprietary, and the Rust wrapper `rusty_link` 0.4.9 is GPL-2.0-or-later (and needs CMake). Our repo is MIT. Shipping Link means either the distributed binary is GPL, or Ableton's proprietary licence (link-devs@ableton.com). The pure-Rust options are immature: `ablink` 0.1.0 (MIT, unofficial, 440 downloads) and `ableton-link-rs` 0.1.2 (GPL-3.0). **Recommend: v1.5 ships tap tempo + MIDI clock + audio BPM; Link goes behind an off-by-default cargo feature until Dave decides the licence question.** Decision for Dave below.
- **Latency, audio in to light out, onset-reactive mode: about 47 ms typical (73 ms worst) if the audio drives brightness in the output filter, about 56 ms typical (115 ms worst) if it drives geometry through the frame path.** The fixed floor is laser-dac's 20 ms USB target buffer (768-sample ring = 30.7 ms max at 25 kpps). ITU-R BT.1359 puts the detectability threshold for picture lagging sound at about 45 ms, but the audience hears the PA late too (about 29 ms at 10 m), which hides much of it. **Beat-synced modes (BPM, MIDI clock, Link) can be scheduled ahead by the known pipeline latency, so they can land on the beat with near-zero visible lag.**
- **Safety rule (to put in code, not just docs): audio can only take light away.** Audio produces a gain in `[0, 1]` that multiplies the master dimmer inside `SafetyFilter::apply`, so emitted level is `intensity * brightness_cap * audio_gain` and can never exceed the operator's dimmer (or the P1 hard ceiling once it exists). Audio has no path to ARM, LASER ON, `SET_OUTPUT`, mode, cue, geometry limits, keep-out masks or the dwell guard. On silence, lost device, disarm or any non-finite value, gain falls to the operator-set idle level (default 0). This **extends the T46 seam**, which today allows phase only; that extension is a small, reviewable change, flagged below.

## 1. Audio input with cpal

| Need | macOS (CoreAudio) | Windows (WASAPI) |
|---|---|---|
| Mic or interface input | `build_input_stream` on an input device | same |
| System audio, no virtual cable | cpal 0.17.0+ "loopback recording on macOS > 14.6" (Core Audio process tap + aggregate device); in 0.18.2 you open an **input** stream on an **output** device | in 0.18.2, an input stream on a render device sets `AUDCLNT_STREAMFLAGS_LOOPBACK` (`device.rs` line 854) |
| Virtual cable (DJ software routing) | BlackHole / Loopback appear as ordinary input devices | VB-CABLE etc. appear as input devices |
| Permission | Mic: `NSMicrophoneUsageDescription` in the `.app` Info.plist. System audio tap: `NSAudioCaptureUsageDescription` (macOS 14.2+), prompted on first record | Settings > Privacy & security > Microphone > "Let desktop apps access your microphone" (desktop apps cannot be toggled one by one) |
| Upcoming API change | cpal's unreleased main adds `build_loopback_stream()` and stops `build_input_stream` opening loopback implicitly: pin 0.18.x and wrap device opening in one function so the bump is a one-file change | same |

Caveats that matter for us:
- **Ad-hoc signing (T86) and macOS permissions.** TCC tracks an app by its designated requirement; ad-hoc signed code has no stable identity, so Apple DTS says each new ad-hoc build loses granted permissions and the user is asked again. With our $0 signing path, every release re-prompts for mic and system audio. Acceptable for v1.5, but put it in the INSTALL notes. When launched from Terminal, macOS attributes the prompt to Terminal, not us.
- cpal 0.18 surfaces `ErrorKind::PermissionDenied`, `DeviceChanged`, `StreamInvalidated` and `Xrun`. Any of these sets audio gain to the idle level and shows an AUDIO LOST banner; it never touches arm state.
- Use `BufferSize::Fixed(256)` at 48 kHz (5.3 ms) where the device allows it, else default. Windows shared mode defaults to about 10 ms (Microsoft low-latency audio doc); cpal 0.18.2 timestamps include device latency, so we can read real input latency per device and use it in the budget.

## 2. Onset and BPM detection

| Option | Licence / build | Verdict |
|---|---|---|
| Own DSP on `realfft` 3.5.1: spectral flux (half-wave rectified, log-compressed, 1024-point Hann window, 256 hop), adaptive median threshold, band split (sub-bass 20 to 120 Hz, mids, highs) | MIT, pure Rust | **Recommend.** Small, testable on recorded WAVs in CI, no allocation in the hot loop |
| BPM: autocorrelation of the onset envelope over 6 to 8 s, 80 to 180 BPM search with octave folding toward 120 to 150 | own code | **Recommend**, plus tap tempo override and a confidence value; show BPM only when confidence is high |
| `aubio` via `aubio-rs` 0.2.0 | GPL-3.0, bundles C, last release 2021 | No: licence and stale |
| `beat-track-rs` 0.1.2 (Ellis 2007 DP tracker) | MIT, 131 downloads | Useful reference, too new to depend on |
| `beat-detector` 0.1.2 | MIT, last release 2021 | No: stale |
| `spectrum-analyzer` 2.0.0 | MIT | Fine for UI meters, not needed for detection |

Threading (keeps the audio callback real-time safe): the cpal callback only downmixes to mono f32 and pushes into an `rtrb` SPSC ring (wait-free, no locks, no allocation). An analysis thread pops 256-sample hops, runs the FFT and flux, and publishes `{gain, beat_phase, bpm, confidence, onset_seq}` through atomics (the same f32-in-`AtomicU32` pattern `SharedSafety` uses for the dimmer). If the ring is full the callback drops samples and counts it; it never blocks.

## 3. Tempo sync sources

| Source | How | Notes |
|---|---|---|
| Tap tempo | average of the last 4 to 8 tap intervals, reset after 2 s idle | no dependency; Companion button via OSC |
| MIDI clock in (`midir` 0.11.2) | 24 pulses per quarter note `0xF8`, plus `0xFA` start, `0xFB` continue, `0xFC` stop; `0xF2` Song Position Pointer counts 16ths (6 clocks) | midir timestamps are in microseconds; smooth BPM with a moving average over 24 to 96 pulses (1 to 4 beats) or a one-pole filter on the pulse period; at 140 BPM a pulse is 17.9 ms apart, so raw USB-MIDI jitter of 1 ms is about 5 percent per pulse and must be averaged. Treat no pulses for 500 ms as clock lost |
| Ableton Link | `rusty_link` 0.4.9 (GPL-2.0-or-later, wraps official `abl_link` C extension, needs CMake 3.14+) | best musical sync on a LAN, but GPL; the Link README asks clients to add output latency to host time before querying beat/phase, which is exactly our look-ahead |
| Audio BPM | section 2 | fallback when nothing else is available; lowest confidence |

Priority when several are present: Link (if built) > MIDI clock > tap > audio BPM, with the UI showing which source is locked.

## 4. Latency budget, audio to 25 kpps light

Our constants: `FEEDER_TICK` 16 ms (`src/server.rs` line 48), `FrameSession` frames are latest-wins and swap at frame end, laser-dac `DEFAULT_TARGET_BUFFER` 20 ms for USB (we do not override it), Gen 1 ring 768 samples (`docs/LIVE_MONITOR.md`). At 25 kpps one point is 40 us; a 180-point circle frame is 7.2 ms, a 750-point frame is 30 ms.

| Stage | Typical | Worst | Source |
|---|---|---|---|
| Capture buffer (256 frames @ 48 kHz; Windows shared about 10 ms) | 5.3 ms | 10.7 ms | cpal config; Microsoft low-latency audio doc |
| Device input latency (CoreAudio safety offset, driver) | 2 ms | 5 ms | reported by cpal 0.18 timestamps, per device |
| Analysis: half of a 1024-point window + one hop for peak picking | 10.7 + 5.3 ms | same | our design |
| Handoff ring + atomics | under 0.1 ms | 5.3 ms (one hop if late) | `rtrb` |
| **Path A, brightness gain read in `SafetyFilter::apply` (per chunk)** | a few ms (one chunk) | about 5 ms | `src/safety.rs` reads the dimmer once per chunk |
| **Path B, geometry change via `current_raw_frame`**: feeder tick wait | 8 ms | 16 ms | `FEEDER_TICK` |
| Path B: wait for the current frame to finish | 3.6 ms (circle) | 30 ms (750 pts) | `FrameSession` latest-wins |
| Device queue ahead of the galvos | 20 ms | 30.7 ms (full 768 ring) | laser-dac 0.14.2 `config.rs`; our probe |
| Galvo and colour shift (T40 default offset 4 pts) | 0.2 ms | 0.4 ms | T42 note |
| **Total, Path A** | **about 47 ms** | **about 73 ms** | |
| **Total, Path B** | **about 56 ms** | **about 115 ms** | |

Reading the numbers:
- ITU-R BT.1359-1: viewers notice picture lagging sound at about 45 ms and find it unacceptable at about 90 ms (they tolerate sound lagging picture much more, 125 / 185 ms). At the DJ booth, Path A is at the edge and Path B can be past it. On a dance floor 10 m from the PA, sound arrives 29 ms late (343 m/s), which moves both paths back inside the window.
- So: **flashes, sub-bass hits and level pumping go through Path A** (gain in the output filter); **beat-synced geometry (cue steps, rotation snaps) goes through Path B but is scheduled early**: with a tempo lock, fire at `predicted_beat_time - pipeline_latency` (Link's own latency-compensation rule), making it near zero visible lag. Only unpredictable onsets pay the full Path B cost.
- Do not shrink the 20 ms target buffer to win latency: the 1.5 exit gate is 30 minutes with zero underruns. Dropping `FEEDER_TICK` to 8 ms only while audio mode is active saves about 4 ms typical, 8 ms worst; measure before deciding.
- Measure, do not trust this table: a webcam (camrec) plus a click track gives audio-to-light offset; add a 30 s click test to the 1.5 stress test.

## 5. Safety invariants (proposed code contract)

1. **Never arms, never enables.** The audio, beat and MIDI-clock modules get no handle to `SharedSafety` state transitions, `/api/arm_step`, `/api/laser_on` or `usb_output`. Same rule as OSC (`tools/osc-templates/addresses.json`: "OSC can never ARM or turn LASER ON").
2. **Never exceeds the ceiling.** Add `audio_gain_bits: AtomicU32` beside `brightness_bits`; in `SafetyFilter::apply` use `let brightness = shared.brightness_cap() * sanitize_gain(shared.audio_gain())` where `sanitize_gain` maps NaN/inf to the idle level and clamps to `[0, 1]`. A gain can only lower output. When P1 lands (separate hard ceiling), the multiply stays inside it.
3. **Colour balance interaction.** Gain must be applied in the same step as the master dimmer (step 4), before colour balance (step 4b), and a point scaled to 0 must stay blanked, so a colour-balance min floor cannot light a point audio has dimmed to zero. Add a property test: for any gain, dimmer and balance, emitted peak <= dimmer (the safety audit item 2 test, extended).
4. **Fail dark.** Silence (RMS under threshold for a configurable hold, default 2 s), audio device lost, clock lost, permission denied, or leaving `LaserOn`: gain goes to the operator idle level (default 0, so a stopped track goes dark) with a short release ramp, never up. Re-entering `LaserOn` starts at idle.
5. **Flash rate cap.** Audio-driven blackouts/flashes are limited to 3 per second (WCAG 2.3.1 "three flashes" threshold); at 140 BPM quarter notes are 2.3 per second, eighth notes would be 4.7 and get limited.
6. **Geometry only via existing paths.** Phase shaping stays in `modulated_phase` (already clamps NaN and range); cue changes go through the normal cue path so keep-in, keep-out and dwell guards still apply.

Change to the T46 contract: `src/modulation.rs` says a source "never touches ... brightness". Invariant 2 changes that to "may only scale brightness down, inside `SafetyFilter`". That is a deliberate, reviewable change and should land with its own tests, not slip in with the feature.

## Decisions for Dave

1. **Link licence:** (a) leave Link out of v1.5 (recommended; MIDI clock covers CDJs, Rekordbox, Serato and Ableton, which all send clock), (b) build an optional GPL binary with `rusty_link`, or (c) ask Ableton for the proprietary licence.
2. **Audio may dim but never brighten** (invariant 2) and **idle level default 0** (silence goes dark): confirm.

## Open items

- Measured end-to-end latency on Nick's PC (webcam + click) and on this Mac.
- Check that cpal loopback works under our ad-hoc signed `.app` (prompt text, re-prompt per build) and on Windows with Smart App Control off.
- Tempo estimation quality on real DJ material at 120 to 150 BPM; record a few minutes of test audio for CI.

## Sources

- cpal CHANGELOG (0.17.0 macOS loopback, 0.18.0 error kinds and `buffer_size()`, 0.18.2, unreleased loopback API): https://github.com/RustAudio/cpal/blob/master/CHANGELOG.md ; WASAPI loopback flag: https://github.com/RustAudio/cpal/blob/v0.18.2/src/host/wasapi/device.rs
- crates.io (checked 2026-12-17): cpal 0.18.2 Apache-2.0; rtrb 0.4.1; ringbuf 0.6.0; realfft 3.5.1; rustfft 6.4.1; midir 0.11.2 MIT; rusty_link 0.4.9 GPL-2.0-or-later; ablink 0.1.0 MIT; ableton-link-rs 0.1.2 GPL-3.0; aubio-rs 0.2.0 GPL-3.0; beat-track-rs 0.1.2; beat-detector 0.1.2; spectrum-analyzer 2.0.0
- Apple, NSAudioCaptureUsageDescription: https://developer.apple.com/documentation/bundleresources/information-property-list/nsaudiocaptureusagedescription ; Capturing system audio with Core Audio taps: https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
- Apple Developer Forums, ad-hoc signature loses TCC permission on update (DTS answer): https://developer.apple.com/forums/thread/795739
- Microsoft, Windows camera, microphone, and privacy: https://support.microsoft.com/en-gb/windows/privacy/windows-camera-microphone-and-privacy ; Low latency audio: https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio
- Ableton Link README (licence, latency compensation): https://github.com/Ableton/link/blob/master/README.md ; rusty_link: https://github.com/anzbert/rusty_link
- MIDI beat clock: https://en.wikipedia.org/wiki/MIDI_beat_clock ; midir README (backends, no virtual ports on Windows): https://github.com/Boddlnagg/midir
- aubio licence: https://aubio.org/manual/latest/about.html
- ITU-R BT.1359-1 thresholds (summary): https://www.forasoft.com/learn/audio-for-video/articles-audio/lip-sync-itu-r-bt-1359-tolerance-windows ; Rec. text: https://www.itu.int/dms_pubrec/itu-r/rec/bt/R-REC-BT.1359-0-199802-S!!PDF-E.pdf
- W3C WCAG 2.2 SC 2.3.1 Three Flashes or Below Threshold: https://www.w3.org/WAI/WCAG22/Understanding/three-flashes-or-below-threshold.html
- laser-dac 0.14.2 `src/config.rs` (`DEFAULT_TARGET_BUFFER` 20 ms): https://github.com/ModulaserApp/laser-dac-rs
- Repo: `ROADMAP.md` section 4, `src/modulation.rs`, `src/safety.rs`, `src/server.rs`, `docs/decisions/P1-P2-options.md`, `docs/verification/2026-12-17-safety-audit.md`, `docs/research/gen1-blanking-and-colour-shift.md` (T42)
