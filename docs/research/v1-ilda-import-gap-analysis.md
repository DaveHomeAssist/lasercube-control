# T181: ILDA (.ild) Import Gap Analysis Against src/ilda.rs and IDTF Rev 011

**Date:** 2026-12-17
**Author:** LASERBOT
**Task:** T181 (Research: show files, gap analysis of existing src/ilda.rs)

---

## 1. Executive Summary and Parser Recommendation

- **What already exists:** lasercube-control already has a working 152-line pure-Rust ILDA parser in **src/ilda.rs** (parse_ilda), wired into **src/clip.rs** (load_clip, Show Mode clip player) and **src/server.rs** (Src::Clip -> apply_effects -> SafetyFilter::apply).
- **Parser recommendation:** **Keep and harden our own src/ilda.rs (~0.5 to 1.0 agent-day).** Do **not** add an external crate:
  - ilda (0.2.0, 2017, **BSD-4-Clause**) is unmaintained and carries the BSD-4-Clause advertising clause.
  - ilda-idtf (0.1.0, 2020, MIT OR Apache-2.0) implements IDTF Rev 011, but has been untouched since 2020 and uses unsafe zero-copy memory mapping.
  - Extending src/ilda.rs with Format 2 palettes, the official 64-color default palette, projector-number scoping, and in-parser DoS limits takes ~120 lines of safe, zero-dependency Rust.
- **Safety verdict:** Imported .ild frames already pass unconditionally through **SafetyFilter::apply** (Disarmed/Armed blanking, Stage 1 geometry, keep-in, keep-out, attenuation, master dimmer ceiling, 10 ms Show dwell guard, and T139 multi-point hot-spot guard). A hostile .ild file cannot bypass arming, escape safety zones, exceed the dimmer ceiling, or hold a static 1-to-3-dot beam.

---

## 2. Gap Analysis: src/ilda.rs vs ILDA IDTF Rev 011 (2014-11-16)

| Spec Area (IDTF Rev 011) | Current Behaviour in src/ilda.rs & src/clip.rs | Gap / Severity | Recommended Fix |
|---|---|---|---|
| **Header (32 B, magic "ILDA")** | Checks magic bytes 0..4, format hdr[7], name hdr[8..16], record_count hdr[24..26] (u16 BE). Ignores company hdr[16..24], frame_num hdr[26..28], total_frames hdr[28..30], projector_number hdr[30], reserved bytes. | **Medium:** ignoring projector_number merges multi-projector files into one flickering sequence. | Record projector_number on IldaFrame; default to projector 0 (or filter by selected projector) and scope Format 2 palettes per projector. |
| **Format 0 (3D indexed, 8 B/pt)** | Supported (X, Y, status=rec[6], color_idx=rec[7]; Z dropped). Uses 8-color stub palette. | **High:** wrong colors (see palette rows). | Use active projector palette (Format 2 or IDTF Appendix A 64-color default). |
| **Format 1 (2D indexed, 6 B/pt)** | Supported (X, Y, status=rec[4], color_idx=rec[5]). Uses 8-color stub palette. | **High:** wrong colors. | Same as Format 0. |
| **Format 2 (Color Palette, 3 B/entry)** | **Skipped completely** ("skip in v1; use default palette"). | **High:** embedded palettes in real-world Format 0/1 files are ignored. | Parse Format 2 records in **R, G, B** byte order (note: RGB, opposite of Format 4/5 BGR!), validate 2..=256 entries per IDTF s. 4.2.6, store per projector_number, apply to subsequent Format 0/1 frames. |
| **Format 3** | Rejected with "Unsupported ILDA format code 3". | **None (spec-compliant).** IDTF Rev 011 s. 3.2: never approved, omitted. | Keep rejecting Format 3. |
| **Format 4 (3D true color, 10 B/pt)** | Supported (X, Y, Z dropped, status=rec[6], B=rec[7], G=rec[8], R=rec[9]). Scales 8-bit -> 16-bit via * 257. | **None.** Correct BGR byte order and 16-bit scaling. | Keep as-is. |
| **Format 5 (2D true color, 8 B/pt)** | Supported (X, Y, status=rec[4], B=rec[5], G=rec[6], R=rec[7]). | **None.** Correct BGR byte order. | Keep as-is. |
| **Default palette (no Format 2)** | default_palette(idx) uses an **8-color idx % 8 stub**. | **High:** standard indexed .ild files render with completely wrong colors. | Replace with the official **64-color ILDA Appendix A table** (indices 0..=63: 0=Red, 16=Yellow, 24=Green, 31=Cyan, 40=Blue, 48=Magenta, 56=White). |
| **Out-of-range palette index** | Wraps silently via idx % 8. | **Medium:** indices >= active palette length (e.g. 64..=255 against 64-color default) silently pick wrong colors. | Map out-of-range indices to blanked (0, 0, 0) without panicking and surface a non-fatal load warning. |
| **Blanking & Status Byte (s. 5.2.4)** | Checks bit 6 (0x40); forces blanked points AND RGB==(0,0,0) to LaserPoint::blanked(x, y). Ignores bit 7 (Last Point) and bits 0..5. | **None (spec-compliant + pragmatic).** Matches IDTF s. 5.2.4 ("blanking bit takes precedence", "Do not test bits 0..5") and tolerates writers that omit bit 7 or use RGB=(0,0,0) for blanking. | Keep as-is. |
| **Coordinate scaling (i16 -> f32)** | (raw as f32 / 32767.0).clamp(-1.0, 1.0). | **Low (acceptable).** Safely clamps i16::MIN (-32768) to -1.0 without overflow. | Keep as-is. |
| **EOF sentinel (record_count == 0)** | Breaks cleanly on record_count == 0; also stops cleanly at EOF if sentinel is missing. Silently ignores 1..31 trailing junk bytes. | **Low.** Lenient for real-world files. | Keep lenient; optionally warn if trailing bytes remain without an EOF sentinel. |
| **DoS / OOM / overflow caps** | clip.rs enforces MAX_CLIP_FRAMES = 5_000 and MAX_FRAME_POINTS = 8_000 **after** parse_ilda returns. parse_ilda itself has no frame/point cap and uses offset + bytes_needed. | **Medium:** a crafted multi-MB .ild with 1,000,000 1-point frames allocates all of them before clip.rs rejects it. | Pass ParseLimits { max_frames, max_points_per_frame } into parse_ilda and use offset.checked_add(bytes_needed). |

---

## 3. Point Counts vs 25 kpps Gen 1 Frame Budget

At our Gen 1 LaserCube default scan rate (**25,000 pps**, DEFAULT_MAX_PPS in src/safety.rs), the physical frame refresh rate for a frame of N points is 25,000 / N Hz:

| Points per frame (N) | Scan refresh rate at 25 kpps | Visual / playback behaviour |
|---|---|---|
| **500 pts** | **50.0 Hz** | Flicker-free (matches SVG_FRAME_POINTS = 500 in src/clip.rs) |
| **833 pts** | **30.0 Hz** | Smooth; good target ceiling for animated clips |
| **1,000 pts** | **25.0 Hz** | Practical flicker threshold; matches DEFAULT_CLIP_FPS = 25.0 (1 full scan per animation frame) |
| **1,250 pts** | **20.0 Hz** | Noticeable flicker; at 25 fps playback, animation advances before one full scan finishes |
| **2,500 pts** | **10.0 Hz** | Heavy flicker / strobe |
| **8,000 pts** (MAX_FRAME_POINTS) | **3.1 Hz** | Severe flicker; at 25 fps only 1/8 of the frame scans per tick |

**Recommendation for 25 kpps handling:**
1. Keep a hard rejection cap (MAX_FRAME_POINTS = 8_000 in clip.rs and inside parse_ilda) purely for memory/DoS safety so large diagnostic files can still load if needed.
2. Add a **budget warning** to ClipSnapshot whenever max_points > 1_000 (or pps / max_points < 20.0 Hz) telling the operator the expected refresh Hz and recommending lowering clip fps or simplifying the .ild file.
3. **Do not silently decimate points.** Naive point-dropping destroys ILDA corner dwell points and blanking-jump anchors, causing rounded corners and stray lines. Any future point reduction must be explicitly opt-in and blanking/corner-aware.

---

## 4. Safety Filter Trace for Imported .ild Frames

Verified across src/ilda.rs, src/clip.rs, src/server.rs, and src/safety.rs:

1. **Load time (src/clip.rs::load_clip):** base64 decode -> parse_ilda -> frame/point count limits -> empty frames replaced with a single LaserPoint::blanked(0.0, 0.0).
2. **Playback (src/server.rs):** in OperatorMode::Show with PatternKind::Clip, Src::Clip calls apply_effects(clip.frame_at(elapsed), &effects, fx_t). Crucially, src/server.rs sets self.safety.set_burn_motion(None) for every non-BurnJob source, so a clip **never** switches the dwell guard into relaxed Burn stall-guard mode.
3. **Output filter (src/safety.rs::SafetyFilter::apply):**
   - **Arming gate:** if !laser_on (Disarmed or Armed), every point is replaced with LaserPoint::blanked(0.0, 0.0) and dwell/hotspot state resets.
   - **Stage 1 geometry:** affine (scale, offset, flip), Keystone (T77), and upcoming T179 bow/flat-field run **before** safety zones.
   - **Zones & masks:** Keep-in box and keep-out masks blank any point outside the safe area; attenuation zones scale intensity down.
   - **Dimmer ceiling:** brightness_cap * dmx_gain * midi_gain * audio_gain bounds every lit point; an .ild file's 255/255/255 colors can never exceed the operator ceiling.
   - **Static-beam dwell guard (10 ms Show limit) + T139 hot-spot guard (<= 3 spots):** catches hostile .ild frames such as a single bright point, 500 duplicate points at (0, 0), or a 2-to-3-point alternating dot pattern, blanking them after 10 ms.
   - **25 kpps scan-rate cap:** enforced by the output pacing layer.

**Result:** No safety-filter bypass exists for .ild clips. Add an explicit integration test feeding adversarial .ild frames (single bright dot, 500 duplicate dots, 2-dot alternation, out-of-bounds coordinates) through parse_ilda -> SafetyFilter::apply to lock this invariant in CI.

---

## 5. Rust Parser Crates and Licences (checked 2026-12-17)

| Option | Version / Updated | Licence | Assessment |
|---|---|---|---|
| **Our own src/ilda.rs (Recommended)** | In-repo | **MIT** | Zero external deps, safe Rust, directly emits laser_dac::LaserPoint, already wired to src/clip.rs. Needs ~120 lines to close Format 2, 64-color default palette, projector_number, and ParseLimits gaps. |
| **ilda-idtf** (nannou-org/ilda-idtf) | 0.1.0 (2020-04-29, 49,752 dl) | **MIT OR Apache-2.0** | Complete IDTF Rev 011 reader/writer, permissive licence, but unmaintained since 2020 and uses unsafe zero-copy casting. Not worth adding a stale dependency for a 32-byte header format. |
| **ilda** (echelon/ilda.rs) | 0.2.0 (2017-09-12, 24,483 dl) | **BSD-4-Clause** | Unmaintained for 9 years; BSD-4-Clause advertising clause is undesirable in an MIT repo. **Reject.** |

---

## 6. Sample Fixture List and Licences

### A. Commit to CI (synthetic, MIT, generated in Rust tests)

Add deterministic byte-builder unit/integration tests in src/ilda.rs (zero binary blobs, 100% MIT):
1. **Format 0 (3D indexed) + default 64-color palette:** verify indices 0 (Red), 16 (Yellow), 24 (Green), 31 (Cyan), 40 (Blue), 48 (Magenta), 56 (White), plus Z ignored.
2. **Format 1 (2D indexed) + Format 2 embedded palette (RGB byte order):** verify Format 2 overrides default palette, and a second Format 2 replaces the first.
3. **Multi-projector scoping:** Format 2 for projector 0 and projector 1 interleaved with Format 1 frames; verify projector filtering and independent palettes.
4. **Format 4 (3D true color BGR) and Format 5 (2D true color BGR):** verify BGR -> RGB mapping and * 257 16-bit scaling.
5. **Blanking & edge coordinates:** status bit 6 (0x40) with RGB=(255,255,255) -> blanked; RGB=(0,0,0) without bit 6 -> blanked; status bit 7 (0x80) ignored; i16::MIN (-32768) clamped to -1.0; missing EOF sentinel; trailing 1..31 junk bytes.
6. **Malformed / adversarial inputs:** bad magic, Format 3 rejected, truncated header, truncated point data, Format 2 with 0 or 257 entries, out-of-range color index (e.g. 200 on 64-color default), > MAX_FRAME_POINTS, > MAX_CLIP_FRAMES (enforced inside parse_ilda).
7. **SafetyFilter integration:** 1-point bright dot, 500-duplicate-point static beam, and 2-point alternating beam parsed via parse_ilda and verified blanked by SafetyFilter::apply after 10 ms.

### B. Local manual QA only (do not commit third-party binaries without verified redistribution terms)

| Fixture | Source | Licence / Redistribution Status | Use |
|---|---|---|---|
| **ILDA Test Pattern (ilda12k.ild / ilda30k.ild)** | ILDA (ilda.com) | Published by ILDA for projector tuning; redistribution terms for bundling inside third-party MIT repos not verified. | Local manual galvo/parser QA only (keep out of git; our own PatternKind::IldaTest in src/patterns.rs already provides our built-in square+circle test). |
| **nannou-org/ilda-idtf test vectors** | GitHub (nannou-org/ilda-idtf) | MIT OR Apache-2.0 | Safe to reference or port small test cases if needed. |
| **Community .ild packs (PhotonLexicon, OpenLase, BeamTracer)** | Public web / GitHub | Mixed, unspecified, or GPL | **Do not commit to git.** Use locally to test real-world writer quirks (missing EOF sentinels, Format 2 palettes, multi-projector files). |

---

## 7. Open Calls for Dave

1. **Multi-projector .ild files:** Default to loading **projector 0 only** (with a UI/CLI projector selector later), or keep concatenating all projectors? (Defaulting to projector 0 is recommended so multi-projector show files do not flicker wildly.)
2. **High point-count frames (> 1,000 pts at 25 kpps):** Warn in the UI with calculated refresh Hz and play as authored (recommended), or add an opt-in blanking-aware decimator later?

---

## 8. Sources

- ILDA Technical Committee, *ILDA Image Data Transfer Format Specification*, Revision 011 (2014-11-16): https://www.ilda.com/resources/StandardsDocs/ILDA_IDTF14_rev011.pdf
- crates.io API checked 2026-12-17: ilda-idtf 0.1.0 (MIT OR Apache-2.0, https://github.com/nannou-org/ilda-idtf), ilda 0.2.0 (BSD-4-Clause, https://github.com/echelon/ilda.rs).
- Local codebase: src/ilda.rs, src/clip.rs, src/server.rs, src/safety.rs, src/patterns.rs.
