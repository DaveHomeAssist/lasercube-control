# T180: Reading Track REMAIN Time from Pioneer/AlphaTheta CDJ/XDJ Decks Without rekordbox (Go / No-Go)

**Date:** 2026-12-17
**Author:** LASERBOT
**Task:** T180 (Research: v1.0 walkthrough CDJ timer)

---

## 1. Verdict and Recommendation

- **Verdict: CONDITIONAL GO (not for the v1.0 exit gate; later booth-cue feature).**
  - **What our timer is today:** the walkthrough REMAIN counter (src/walkthrough/view.rs, src/walkthrough/window.html, T91) is a *walkthrough procedure* countdown drawn like a CDJ display. It counts down the estimated seconds left in the walkthrough steps; it is not a music-track timer.
  - **Feasibility without rekordbox:** yes, over Ethernet Pro DJ Link, with a sharp split by hardware generation:
    1. **CDJ-3000 (and newer devices that send 0x0b):** a pure-Rust, zero-dependency UDP listener (~1.0 to 1.5 agent-days) reads 0x0b Absolute Position packets on UDP 50001 (about every 30 ms: track length in seconds, playhead in ms, pitch, BPM) plus 0x0a CDJ status on UDP 50002 (play, on-air, master). No rekordbox, no dbserver TCP queries, no ANLZ parsing, no JVM or Node runtime.
    2. **Legacy Nexus / NXS2 / XDJ-1000MK2 / XDJ-XZ / XDJ-AZ / Opus Quad booths:** feed the same seam from an external sidecar (~1.0 agent-day for the receiver seam) such as **Beat Link Trigger** (built on beat-link, EPL-2.0) or **prolink-connect** (Node/TypeScript, MIT), forwarding normalized JSON over localhost HTTP or OSC. Reimplementing dbserver TCP, NFS/PDB/ANLZ beat-grid downloads, and Opus Quad metadata archives in Rust is high effort and high risk for a secondary timer.
  - **Recommendation:** define one tiny, source-agnostic DeckRemainSnapshot seam (HTTP POST /api/deck-remain or OSC) first. Then, if Dave's booths are CDJ-3000, add the ~150-line pure-Rust listener behind --prolink-iface <ip> (off by default). If Dave needs NXS2 / XDJ-XZ / mixed club rigs, feed the same seam from the sidecar.

---

## 2. Existing Walkthrough Timer Seam (src/walkthrough/)

- src/walkthrough/runner.rs initializes secs_left from wt.est_total_sec() and subtracts each completed step's est_sec.
- src/walkthrough/view.rs exposes PromptView { minutes_left: u32, secs_left: u32, ... }, commented: "Estimated seconds left when this prompt was built; the window counts it down live as REMAIN (T91)."
- src/walkthrough/window.html renders the REMAIN cell and ticks it down locally every second.

Nothing in src/ today reads CDJ state.

### Proposed integration seam

Do not overwrite the walkthrough procedure countdown. Add an optional, display-only DeckRemainSnapshot that can feed a separate DECK REMAIN tile:

~~~rust
pub struct DeckRemainSnapshot {
    pub player: u8,                     // 1..=6
    pub playing: bool,
    pub on_air: bool,
    pub is_master: bool,
    pub track_length_ms: u64,
    pub playhead_ms: u64,
    pub nominal_remain_ms: u64,         // track_length_ms - playhead_ms
    pub pitch_adjusted_remain_ms: u64,  // nominal / (1 + pitch_pct / 100)
    pub pitch_pct: f32,                 // e.g. +3.26
    pub effective_bpm: Option<f32>,
    pub source: &'static str,           // "prolink-0x0b" | "sidecar"
    pub updated_at_ms: u64,             // monotonic; stale after 1500 ms -> "--:--"
}
~~~

- **Active deck:** prefer on_air && playing, then is_master && playing, or an operator-pinned --deck N. on_air comes from the mixer Channels On Air packet (0x03, UDP 50001) or the status flags; the exact on-air bit offset is not re-verified here, so copy it from beat-link at implementation time.
- **Nominal vs pitch-adjusted REMAIN:** nominal_remain_ms is track time left, which is what the CDJ itself shows for REMAIN when tempo is changed. Real wall-clock time left is nominal / (1 + pitch_pct / 100) (guard pitch <= -99%). How the CDJ-3000 display itself treats pitch for REMAIN is unverified. Suggestion: show nominal track time by default (matching the deck display) and wall-clock as an option.
- **Safety invariant:** read-only and display-only. It never arms the laser, never fires cues, never changes the dimmer ceiling, and shows --:-- if packets stop for more than 1.5 s.

---

## 3. Pro DJ Link Protocol Mechanics (No rekordbox Required)

Per Deep Symmetry's *DJ Link Ecosystem Analysis* and the beat-link source (PrecisePosition.java):

| UDP Port | Direction | Packet kinds needed | Purpose |
|---|---|---|---|
| **50000** | Broadcast (about every 1.5 s) | Keep-alive / announce | Device discovery and Virtual CDJ registration; needed before players send 0x0a status packets addressed to us on 50002 |
| **50001** | Broadcast | 0x03 Channels On Air, **0x0b Absolute Position** (CDJ-3000), 0x28 Beat | On-air flags, beats, and 30 ms position + track length on CDJ-3000 |
| **50002** | Status to registered Virtual CDJs (about every 200 ms) | 0x0a CDJ Status, 0x29 Mixer Status | Play/pause, master, pitch, beat number, loaded track ID/slot |
| **TCP dbserver** (port found via port 12523) | Unicast to the player holding the media | Metadata queries (or NFS read of the USB) | **Legacy decks only:** track duration and ANLZ beat grid for playhead/REMAIN estimates |

### CDJ-3000 0x0b Absolute Position packet (offsets verified in beat-link PrecisePosition.java)

Sent about every 30 ms on UDP 50001 while a track is loaded, including while paused, scratching, looping or reversing:

| Offset | Size | Meaning |
|---|---|---|
| 0x00..0x0a | 10 B | Magic header |
| 0x0a | 1 B | Packet kind = 0x0b |
| 0x21 | 1 B | Player / device number |
| 0x24..0x28 | 4 B | Track length in whole seconds, rounded down (big endian) |
| 0x28..0x2c | 4 B | Playhead position in milliseconds |
| 0x2c..0x30 | 4 B | Pitch, signed percentage x 100 (e.g. +3.26% = 326) |
| 0x38..0x3c | 4 B | Effective BPM x 10 (0xffffffff if unknown) |
| total | 60 B (0x3c) | |

**Key consequence:** on a CDJ-3000, 0x0b alone gives track length, playhead and pitch every 30 ms, with no dbserver, NFS or rekordbox. Length is quantized to 1 s (rounded down), fine for a MM:SS display. **Unverified:** whether a CDJ-3000 broadcasts 0x0b to a purely passive listener bound to 50001. If it does not, announcing as a Virtual CDJ with player number 7 on 50000 is the standard approach, and it also gets 0x0a status on 50002. Bench-check on real hardware.

### Pre-CDJ-3000 decks (CDJ-2000NXS2, CDJ-2000NXS, XDJ-1000MK2, XDJ-XZ)

Older players do not send 0x0b (Deep Symmetry: before the CDJ-3000, position had to be derived from beat packets plus a downloaded beat grid). To compute REMAIN without rekordbox:
1. Announce as a Virtual CDJ on 50000 to receive 0x0a status on 50002 (track ID, slot, beat number, pitch, play state).
2. Get track duration and ANLZ beat timestamps from dbserver over TCP or by reading rekordbox export.pdb + ANLZ files via NFS.
3. Interpolate playhead between 0x28 beat packets using the grid and current pitch.
4. **Accuracy caveats:** degrades with scratching, non-beat-aligned loops, and unanalyzed tracks; on rigs with four real players, dbserver queries are not available to a Virtual CDJ numbered outside 1..4, so beat-link falls back to NFS / metadata archives.

---

## 4. Player and Firmware Compatibility Matrix

| Hardware | Pro DJ Link Ethernet | 0x0b Absolute Position | REMAIN without rekordbox | Notes |
|---|---|---|---|---|
| **CDJ-3000** | Yes (players 1..6) | **Yes** (30 ms, UDP 50001) | **Yes, native UDP** | Best case for a pure-Rust listener. Minimum firmware for 0x0b not verified |
| **CDJ-2000NXS2 / NXS / 900NXS / XDJ-1000 / XDJ-1000MK2 / XDJ-700** | Yes (players 1..4) | No | Yes, via beat-link / prolink-connect (rekordbox-analyzed media) | Needs metadata for duration + beat grid; unanalyzed tracks have no beat interpolation |
| **XDJ-XZ** | Yes | Not verified (no claim found) | Via beat-link (not re-verified here) | Verify on target firmware |
| **XDJ-AZ** | Yes | Not verified; beat-link BeatFinder.java carries an XDJ_AZ_NAME check, suggesting special handling | Via beat-link 8.x (verify) | Device Library Plus quirks; do not assume NXS2 behaviour |
| **CDJ-3000X** | Not verified | Not verified | Not verified | No source read for this model |
| **Opus Quad** | Not full Pro DJ Link | No | Only with pre-built metadata archives in Beat Link Trigger | Deep Symmetry: "does not attempt to truly implement the Pro DJ Link protocol"; cannot serve database/metadata over the network |
| **XDJ-RX / RX2 / RX3, DDJ controllers, CDJ-350 / 850 / 900 (non-Nexus)** | Not verified here | n/a | Treat as unsupported until checked | AlphaTheta's supported-units list returned 403 to our fetch, so this row is not source-verified |

---

## 5. Venue Network Setup and Live-Booth Risk

- **Physical setup:** wired Ethernet from the operator laptop to the booth switch shared with the CDJs and mixer. Avoid Wi-Fi.
- **IP addressing:** CDJs use DHCP when a DHCP server is present, otherwise IPv4 link-local (169.254.x.x). The laptop NIC must end up on the same subnet.
- **Firewall:** allow UDP 50000, 50001, 50002 (and TCP dbserver for legacy decks) on the booth Ethernet interface only; bind to that interface IP so nothing leaks to Tailscale or venue Wi-Fi.
- **Player-slot collision risk:** real players use slots 1..4 (1..6 on CDJ-3000). Announcing a Virtual CDJ with a number held by a real deck risks disrupting that deck. Deep Symmetry suggests a value like 07. Real-world severity of a collision is not quantified here; treat it as must-avoid.
- **Tradeoff:** a Virtual CDJ numbered outside 1..4 (1..6 on CDJ-3000) cannot do dbserver metadata requests, which matters only for legacy decks.
- **Read-only rule:** never send 0x19 Load Track, 0x26 Master Handoff, 0x2a Sync Control or 0x02 Fader Start.

---

## 6. Libraries, Crates, and Licences (checked 2026-12-17)

| Project | Language | Version | Licence | Fit with MIT lasercube-control | Notes |
|---|---|---|---|---|---|
| beat-link (Deep Symmetry) | Java | 8.1.0-SNAPSHOT (main pom.xml) | **EPL-2.0** (LICENSE.md; pom.xml still says EPL 1.0) | Sidecar only | Gold standard; has PrecisePosition, legacy metadata paths, Opus Quad handling |
| beat-link-trigger | Clojure | 8.x | EPL-2.0 (project.clj) | Sidecar only | Show-control tool on top of beat-link; needs a JVM |
| prolink-connect (Evan Purkhiser) | TypeScript / Node | 0.11.0 | MIT | Node sidecar | Has a CDJ-3000 / position-support change in its history; depth of 0x0b support not verified |
| prodjlink-rs (Compellerai) | Rust | 0.2.0 (2026-05-17) | MIT | Compatible | Joins as a virtual player, reads 50001/50002, dbserver metadata; 0x0b support not verified |
| rustjay-prodjlink | Rust | 0.1.0 (2026-11-25) | MIT | Compatible | Fork of prodjlink-rs, 15 downloads |
| prolink (usr-ein) | Rust | 0.5.0 (2026-10-14) | **GPL-3.0-only** | Do not link | Copyleft conflicts with MIT |

---

## 7. Rust vs Sidecar

| Dimension | Pure-Rust 0x0b + 0x0a listener | Sidecar (beat-link-trigger or prolink-connect) |
|---|---|---|
| Decks covered | CDJ-3000 (and any device sending 0x0b) | All Pro DJ Link decks; Opus Quad with archives |
| Extra runtime | None | JVM or Node.js |
| Code | ~150 lines checked UDP parsing | ~80 lines ingest seam plus a small bridge |
| Effort | 1.0 to 1.5 agent-days plus a CDJ-3000 bench check | 1.0 agent-day for the seam plus bridge script |
| Licence | MIT, no third-party code | Separate process, so EPL-2.0 stays outside our binary |

**Phased plan:** (1) land the DeckRemainSnapshot ingest seam and optional UI tile; (2) add the pure-Rust 0x0b listener behind --prolink-iface if shows run on CDJ-3000s; (3) use Beat Link Trigger as the sidecar for NXS2, XDJ-XZ or Opus Quad venues.

---

## 8. Open Calls for Dave

1. Confirm CDJ track REMAIN is not part of the v1.0 exit gate.
2. Which decks do your venues mostly have: CDJ-3000 (native listener) or mixed NXS2 / XDJ-XZ (sidecar)?
3. Keep procedure REMAIN separate from DECK REMAIN, and show nominal track time or pitch-adjusted wall-clock time?

---

## 9. Sources

- Deep Symmetry, *DJ Link Ecosystem Analysis*, Tracking BPM, Beats, and Position: https://djl-analysis.deepsymmetry.org/djl-analysis/beats.html
- Deep Symmetry, *DJ Link Ecosystem Analysis*, Detailed Device Status (Virtual CDJ, player number 07, 1..6 on CDJ-3000, dbserver warning): https://djl-analysis.deepsymmetry.org/djl-analysis/vcdj.html
- Deep Symmetry, *DJ Link Ecosystem Analysis*, Packet Types: https://djl-analysis.deepsymmetry.org/djl-analysis/packets.html
- beat-link source and licence: https://github.com/Deep-Symmetry/beat-link (src/main/java/org/deepsymmetry/beatlink/PrecisePosition.java, LICENSE.md, pom.xml)
- beat-link-trigger: https://github.com/Deep-Symmetry/beat-link-trigger ; Opus Quad guide: https://blt-guide.deepsymmetry.org/beat-link-trigger/OpusQuad.html
- prolink-connect: https://github.com/evanpurkhiser/prolink-connect
- crates.io API, checked 2026-12-17: prodjlink-rs 0.2.0 (MIT), rustjay-prodjlink 0.1.0 (MIT), prolink 0.5.0 (GPL-3.0-only)
- Local code: src/walkthrough/view.rs, src/walkthrough/runner.rs, src/walkthrough/window.html
