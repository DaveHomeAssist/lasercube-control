# Research: MIDI Time Code (MTC) input and shared T152 timecode seam (T172)

Date: 2026-12-17. Author: LASERBOT. Task: T172 (go/no-go for MTC input and how it shares T152's timecode seam).
Code read: `src/timecode.rs` (T121: `TimecodeMode`, `TimecodeFps`, `Timecode`, `MtcDecoder`, `encode_mtc_quarter_frames`, `TimecodeEngine`, `spawn_mtc_listener`), `tests/timecode.rs`, `Cargo.toml` (`midir = "0.10"`), `docs/research/v2-ltc-timecode-input-go-no-go.md` (T151). Crate metadata checked against the crates.io API and GitHub on 2026-12-17. Nothing was built or run for this note.

## Answer

**GO** (upgrade and unify, not greenfield): `midir = "0.10"` and a first-pass `MtcDecoder` plus `spawn_mtc_listener` are already in the tree from T121, so MTC input does not need a new MIDI transport crate. However, the current T121 decoder has concrete production gaps (stale `seen_mask` after the first cycle, no 29.97 drop-frame minute skip, no reverse playback, no lock/jump gating, no freewheel or clock-fit offset). The right move is to put MTC, LTC (T152) and OSC behind one shared `TimecodeSource` seam and back both MTC and LTC with `timecode-tools =0.1.0` (MIT, zero dependencies, no `unsafe`), which already ships both `LtcReceiver` and `MtcReceiver` under a single `TimecodeReceiver` trait.

- **Effort:** about 1 to 1.5 agent-days if landed alongside or right after T152 (reusing `midir` port discovery, the shared seam, and `timecode-tools =0.1.0`).
- **Safety contract (unchanged from T121 and T151):** off by default (`--timecode mtc`), only selects cues and crossfades under the operator dimmer ceiling; never arms, never turns LASER ON, never sends `SET_OUTPUT`, never writes `SafetyConfig`, and blackout always overrides timecode.

## 1. MTC protocol mechanics: Quarter-Frame vs Full-Frame SysEx

| Message | Wire format | Rate / timing | Role |
|---|---|---|---|
| **Quarter-Frame (QF)** | 2 bytes: `0xF1 <piece:3 \| data:4>` (pieces `0..7`, 4 bits each: frame L/H, sec L/H, min L/H, hour L, hour H + 2-bit rate) | 4 messages per frame (8 messages = 2 full frames to assemble one complete HH:MM:SS:FF) | Continuous playback clock (forward: pieces `0..7`; reverse: pieces `7..0`) |
| **Full-Frame SysEx** | 10 bytes: `F0 7F <chan> 01 01 <rate:2 \| hr:5> <mn:6> <sc:6> <fr:5> F7` (`chan = 0x7F` is broadcast) | Sent once on locate, scrub, or jump while stopped | Instant position locate without waiting 2 frames; does not imply playback is running |

Frame-rate bits (2 bits in QF piece 7 bits `2..1` and Full-Frame byte 5 bits `6..5`): `00` = 24 fps, `01` = 25 fps, `10` = 29.97 drop-frame, `11` = 30 fps non-drop. Because transmitting 8 quarter-frames takes exactly 2 frames, the time at the arrival of piece 7 in forward playback is **2 frames ahead** of the encoded start value (and piece 3 is 1 frame ahead of the previous full lock). In reverse playback, pieces arrive `7..0` and the decoded value at piece 0 is 2 frames behind.

### Audit of T121's existing `src/timecode.rs`

Reading `src/timecode.rs` shows six concrete gaps to fix when moving MTC onto the T152 seam:

1. **Stale `seen_mask`:** `MtcDecoder::push_bytes` sets `seen_mask |= 1 << piece` and never clears it after piece 7. After the first cycle, any dropped or reordered quarter-frames still trigger an emit on piece 7 using stale nibbles from an earlier cycle.
2. **No 29.97 drop-frame skip:** `Timecode::advance_frames` wraps `0..29` at every minute boundary instead of skipping frames `00` and `01` on minutes not divisible by 10.
3. **No reverse playback:** Only forward piece ordering (`piece == 3`, `piece == 7`) is handled; reverse QF (`7..0`) corrupts nibbles.
4. **No lock or jump gating:** The first completed cycle or a single Full-Frame SysEx immediately calls `on_timecode` and fires a cue, with no pre-roll lock and no 2-frame jump confirmation.
5. **No freewheel or clock-fit offset:** `TimecodeEngine` jumps discretely on piece 3 and piece 7 with no timestamped least-squares fit, no output-latency offset, and a hard `TIMECODE_LOSS_MS = 1000` cutoff without freewheel.
6. **No shared source seam:** `TimecodeEngine` directly owns `mtc: MtcDecoder` and exposes separate `handle_mtc` and `handle_osc` entry points.

## 2. Chase, lock, jump and freewheel behaviour (aligned with T151/T152)

| Behaviour | T151/T152 LTC rule | Proposed MTC rule | Rationale |
|---|---|---|---|
| **Lock (pre-roll)** | 5 contiguous frames (~170 to 210 ms) | 5 contiguous frames (2.5 QF cycles, ~167 to 208 ms), configurable 2 to 25 | Matches LTC feel; rejects startup glitches and half-cycles |
| **Jump confirmation** | 2 contiguous frames on the new timeline | 2 contiguous frames on the new timeline (1 full QF cycle) | Ignores a single corrupt MIDI packet without missing real DAW skips |
| **Full-Frame SysEx** | N/A (LTC has no locate packet) | Emit `Locate(tc)`: updates UI display and parks cue selection if armed + chase-on-locate is enabled, does **not** start freewheel | Per MTC spec, Full-Frame is sent while stopped/locating; freewheeling on a locate would drift past cues |
| **Freewheel on dropout** | 0.5 s default (configurable 0 to 2 s), then T121 `Lost` at 1 s | Same: 0.5 s default (0 to 2 s) via clock model, then `Lost` (hold current cue, log once) | Identical operator mental model across MTC and LTC |
| **Reverse / scrub** | Treat backwards motion as a jump; no reverse crossfade; hold if speed outside 0.9x to 1.1x | Same: decode reverse QF cleanly (or ignore reverse QF while holding), never run crossfades backwards | Prevents rapid cue thrashing during DAW scrubbing |

## 3. How real show rigs send MTC

| Rig / software | Native MTC out? | How shows actually send MTC (verified 2026-12-17) | Notes for our setup |
|---|---|---|---|
| **QLab 5** (Figure 53) | **Yes** (any QLab license) | Timecode cues generate MTC (and LTC) natively; supports multiple independent simultaneous streams with selectable frame rate and MIDI patch (macOS IAC, USB-MIDI, or RTP-MIDI) | Cleanest native MTC master; no bridge needed |
| **Ableton Live** | **No** (native sync is MIDI Clock and Ableton Link only) | Use Max for Live + a bridge such as Showsync **LiveMTC** (free, Live 11.1+ with Max for Live). On macOS routes via IAC; on Windows requires a virtual MIDI port such as `loopMIDI` | Expect 1 to 4 ms extra bridge jitter; Windows needs virtual MIDI port |
| **Resolume Arena** | **No** (native SMPTE is **LTC input** only, 2 audio channels, Arena edition) | Resolume is normally a timecode follower, not a generator. If a VJ rig drives lasers, both Resolume and `lasercube-control` should chase the same upstream master (QLab or DJ bridge), or use OSC/DMX | Do not plan on Resolume as an MTC source |
| **Pioneer / AlphaTheta CDJ & rekordbox** | **No** (CDJs speak **Pro DJ Link** over Ethernet) | Run a Pro DJ Link bridge: **TC Supply ShowKontrol Live**, **ProDJLink / Timecode Live**, or **TimecodeLink** to convert deck playhead into MTC and/or LTC over MIDI or RTP-MIDI. (SoundSwitch integrates with rekordbox/Engine DJ for beat-grid DMX lighting; MTC master output is not verified as its role.) | Bridge runs on FOH or booth laptop; wired Ethernet/USB-MIDI strongly preferred over Wi-Fi |

## 4. Rust crates and licenses

| Crate | Version (2026-12-17) | License | In tree? | Role / verdict |
|---|---|---|---|---|
| `midir` | `0.10` in `Cargo.toml` (latest `0.11.2`) | MIT | **Yes** | MIDI input transport and hotplug port polling; keep as-is (no need to bump for T172) |
| `timecode-tools` | `=0.1.0` | MIT | Planned in T152 | Zero dependencies, no `unsafe`. Provides both `LtcReceiver` and `MtcReceiver` under `TimecodeReceiver` with lock, 2-frame jump, lost, latency offset and least-squares `frames_at` clock. **Recommended** |
| `smpte-timecode` | `0.1.1` | MIT OR Apache-2.0 | No | Drop-frame arithmetic + MTC decoder/encoder, but no LTC and no clock-fit receiver; redundant if T152 uses `timecode-tools` |
| In-repo `MtcDecoder` upgrade | N/A | MIT | Partial (T121) | ~150 lines to fix `seen_mask`, DF arithmetic, reverse QF and gating. Good fallback if Dave rejects `timecode-tools` |

Using `timecode-tools =0.1.0` for both LTC (T152) and MTC avoids maintaining two different lock/jump/clock implementations. The same pin-and-review caveat from T151 applies (one release from one publisher, two months old).

## 5. Latency and jitter budget

| Stage | Typical value (30 fps) | Note |
|---|---|---|
| MTC quarter-frame cadence | 8.33 ms per QF (33.3 ms per frame; 66.7 ms for initial 8-QF assembly) | After lock, every QF updates the least-squares clock fit |
| Transport jitter (USB-MIDI / IAC / `loopMIDI`) | 1 to 4 ms | Wired RTP-MIDI on LAN is ~1 to 5 ms; Wi-Fi RTP-MIDI can spike 10 to 50+ ms (avoid for tight laser sync) |
| `midir` callback + channel handoff | < 1 ms | Callback stamps monotonic `Instant` immediately on byte arrival |
| Engine to light (frame path + `laser-dac` 20 ms USB target) | 25 to 50 ms | Same T95 budget as LTC |
| **Raw uncompensated total** | **~30 to 60 ms** (1 to 2 frames) | Better than LTC (no 1-frame audio-end read delay or cpal buffer) |
| **Compensated residual** | **~1 to 5 ms** (well under 1 frame) | With `frames_at(now)` clock fit + operator `--tc-offset-frames` |

## 6. Shared T152 timecode seam

Instead of T152 adding a parallel `LtcSource` beside `TimecodeEngine::handle_mtc`, define one source-agnostic seam in `src/timecode.rs` that MTC, LTC and OSC all feed:

```rust
pub enum TimecodeLockState {
    Unlocked,
    Locked,
    Freewheel,
    Lost,
}

pub enum TimecodeEvent {
    Lock(Timecode),
    Frame { tc: Timecode, at_ns: u64 },
    Jump(Timecode),
    Locate(Timecode), // MTC Full-Frame SysEx while stopped
    Lost,
}

pub trait TimecodeSource: Send {
    fn name(&self) -> &'static str;
    fn lock_state(&self) -> TimecodeLockState;
    fn detected_fps(&self) -> Option<TimecodeFps>;
    fn poll(&mut self, now_ns: u64) -> Vec<TimecodeEvent>;
    fn predicted_ms(&self, now_ns: u64) -> Option<u64>;
}
```

- **Implementations:**
  - `MtcSource`: wraps `timecode_tools::receiver::MtcReceiver` (fed timestamped `MidiChunk`s from `spawn_mtc_listener` via a bounded channel). Full-Frame SysEx maps to `TimecodeEvent::Locate`.
  - `LtcSource` (T152): wraps `timecode_tools::receiver::LtcReceiver` (fed timestamped `PcmChunk`s from `cpal`).
  - `OscSource`: wraps `parse_osc_timecode` with the same lock/lost timeout reporting.
- **Consumer (`TimecodeEngine`):** consumes `TimecodeEvent` plus `predicted_ms(now_ns)` with the shared `--tc-offset-frames` compensation. `TimecodeAction` stays restricted to `FireCue` and `Lost`, keeping the T121 safety invariant enforced by the type system.
- **UI / `/api/state`:** `inputs.timecode` reports `source`, `lock_state`, `fps`, `current_label`, `offset_frames` and `next_cue` identically regardless of whether MTC, LTC or OSC is active.

## 7. Test plan

1. **Quarter-frame continuity:** feed valid 8-QF cycles at 24, 25, 29.97 DF and 30 fps; verify lock only after 5 contiguous frames and cue fires within 1 frame using `predicted_ms`.
2. **Dropped QF rejection (fixes T121 `seen_mask` bug):** drop piece 4 mid-cycle and send piece 7; verify no stale timecode is emitted and no false jump occurs.
3. **29.97 DF boundary:** verify `00:00:59;29` advances to `00:01:00;02` and `00:09:59;29` advances to `00:10:00;00`.
4. **Full-Frame SysEx locate:** send `F0 7F 7F 01 01 ... F7`; verify `Locate` updates display/position and does **not** freewheel forward when no QFs follow.
5. **Jump & reverse:** confirm forward/backward jump takes 2 contiguous frames; reverse QF does not run crossfades backwards.
6. **Freewheel & loss:** 300 ms MIDI dropout stays locked/freewheeling without `Lost`; 1.2 s dropout emits one `Lost`, holds current cue, and relocks cleanly without double-firing.
7. **Safety:** MTC stream while DISARMED produces zero output changes; `TimecodeAction` cannot arm, turn LASER ON, call `SET_OUTPUT(1)`, or edit `SafetyConfig`; blackout overrides active timecode cues.
8. **Hardware bench (virtual MIDI / QLab or LiveMTC):** run a 60 s stream at 25 and 29.97 DF over IAC / `loopMIDI` and confirm zero false jumps and clean hotplug disconnect/reconnect.

## 8. Open calls for Dave

1. **Full-Frame SysEx while armed:** should a stopped DAW locate (Full-Frame SysEx) immediately park the laser on that timestamp's cue, or only update the display until playback Quarter-Frames lock? (Default recommendation: display-only until QFs lock, with an opt-in "chase on locate" toggle.)
2. **Shared seam timing:** fold this MTC upgrade directly into T152 (so T152 introduces `TimecodeSource` for both LTC and MTC at once, +0.5 to 1 agent-day) or queue it as a separate follow-up right after T152?

## Sources

- QLab 5 Documentation, Timecode Cues (native MTC and LTC output, multiple streams): https://qlab.app/docs/v5/networking/timecode-cues/
- Ableton Help, Synchronizing Live via MIDI (MIDI Clock / Link; no native MTC): https://help.ableton.com/hc/en-us/articles/209071149
- Showsync Support, LiveMTC (Max for Live MTC bridge for Ableton Live, macOS IAC / Windows virtual MIDI): https://support.showsync.com/sync-tools/livemtc/introduction
- Resolume Support, SMPTE (Arena-only LTC audio input, follower model): https://resolume.com/support/en/smpte
- TC Supply, ShowKontrol Live (Pro DJ Link to show timecode): https://www.tc-supply.com/showkontrol-live
- ProDJLink, Timecode documentation: https://www.prodjlink.com/help/timecode
- `timecode-tools` crate 0.1.0 (MIT, `LtcReceiver` + `MtcReceiver` + `TimecodeReceiver`): https://crates.io/crates/timecode-tools and https://github.com/ShowBuildLaboratories/timecode-tools-rs
- `midir` crate (MIT): https://crates.io/crates/midir
- `smpte-timecode` crate 0.1.1 (MIT OR Apache-2.0): https://crates.io/crates/smpte-timecode
- Repo: `src/timecode.rs`, `tests/timecode.rs`, `Cargo.toml`, `docs/research/v2-ltc-timecode-input-go-no-go.md` (T151)
