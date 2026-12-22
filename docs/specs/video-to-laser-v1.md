# Laser Live video-to-laser specification v1

Simulator prototype · [Implementation record](#8-implementation-record) · Simulator only · [Task queue](../../TASKS.md) T210–T221

## 1. Scope and evidence

Approved sequence: build one video-to-vector engine, convert local files, then receive live video from Resolume. Both produce simulator previews. This document records design decisions for implementation review. Simulator-only implementation is authorized. Release and physical output remain excluded. All numeric limits, transport choices and UI details below are proposed defaults unless attributed to source.

Success means an operator can trim a ten-second logo or dancer clip, adjust its outlines, review the entire animation, and later feed the same look from a selected Resolume composition. Video supplies pixels. OSC cue control alone cannot deliver those pixels. LaserOS is a workflow reference and is never a runtime dependency.

Baseline inspected at [b37072d](https://github.com/DaveHomeAssist/lasercube-control/tree/b37072d5af8873cd9890b8f9988417faacd66b3e).

- [Media Picker and SVG Motion v2](media-picker-and-svg-motion-spec-v2.md) sections 2, 4, 5 and 6 exclude video from the first SVG scope and propose library, assignment, bake and regression contracts. SVG Motion starts with paths. Video has to discover paths. Keep separate editors.
- [Clip renderer](../../src/clip.rs) has Clip, frame_at, svg_show_frame, nearest ordering and corner handling. SVG_FRAME_POINTS is 500. MAX_FRAME_POINTS is 8,000 and MAX_CLIP_FRAMES is 5,000. Import ceilings are not rendering targets.
- [Server](../../src/server.rs) owns POST /api/clip and a 4 ms frame build budget. Keep conversion off that thread and outside the existing clip upload API. Preserve [safety processing](../../src/safety.rs) unchanged.
- T196–T201 are todo on this base. [e6541b0](https://github.com/DaveHomeAssist/lasercube-control/tree/e6541b0f8c9634cbd9ae5e63246f4c8d63219824) is a separate reference for sequence framing and playback. Reconcile actual interfaces before integration. Do not assume that branch or local Blind timing changes have landed.
- CueForge reference checkout d63e7c3, docs/native-ndi.md, src/main/ndiReceiverUtility.ts, ndiRuntimeManager.ts, ndiSdkAdapter.ts, src/main/mediaLibrary.ts, scripts/fixtures/ndi-mock.c and scripts/test-native-ndi.mjs. Reuse bounded delivery, exact source identity, lifecycle tests and relinking concepts. Verify revision and MIT notices before porting any fixture. No Electron, Koffi or private runtime dependency implied.

## 2. Simulator isolation is the first acceptance gate

Expose Clips → Video only to a dedicated simulator process with mock output, disarmed state and no hardware-capable backend. Check on the server at creation, every action and result publication. Unknown capability, existing external engine, hardware-enabled startup or lost session invalidates the job and clears preview. UI hiding alone fails this requirement.

Use a private preview buffer and independent monotonic clock. Show original pixels, pre-filter vector paths and an optional filtered simulation using a detached copy of the existing filter state. Preserve normal disarmed Live behaviour. No Apply, cue fire, output routing, device discovery, arming, safety mutation or hardware lock changes. Do not use Burn (the separate engraving workflow), write to the active Clip, expose a DAC handle or send frames to an output queue. Space and Escape retain existing blackout semantics even in text fields. Cancel and close release preview resources.

Test with fake capability records, a mock clock and a failing output spy. Assert zero device calls, zero writes to the active show and unchanged arm, dimmer, rate, filter, lock and safety configuration across success, failure, cancellation and reconnect. No physical devices or real output tests in any ticket.

## 3. Shared engine contract

Proposed Rust module src/video with frame, preprocess, contours, temporal, render, bake and sources submodules. Keep the pure conversion function independent of UI, filesystem, clock, decoder and sender.

| Contract | Required data and validation |
|---|---|
| InputFrame | Session generation, source ID, sequence, presentation time in integer microseconds, monotonic arrival for live frames, width, height, stride, format, owned bytes. RGB8, BGRA8 or BGRX8. Validate checked arithmetic, positive stride at least row bytes, full buffer and 16 MiB cap before allocation. Reject dimensions over 1920 long side or 1080 short side, zero dimensions and unsupported formats. |
| RecipeV1 | Version, look, edge threshold, blur, minimum component area, simplification tolerance, stability, fixed crop, orientation, colour mode, analysis size. Reject nonfinite, unknown version or invalid ranges. Persist resolved values. |
| TraceState | Previous accepted paths, IDs and analysis image for one generation only. Explicit reset on seek, scene cut, discontinuity, recipe change, resize, source change or stop. |
| Result | Source generation and timestamp, normalized ordered paths, blank-separated rendered points, diagnostics and next state. Distinguish valid black, reduced detail, budget blank and error. Never reuse a previous image on failure. |

### Deterministic processing order

1. Apply orientation and pixel aspect ratio once, composite alpha on black and convert declared SDR colour to RGB. Reject HDR or unsupported colour metadata with a named error. Fit the complete crop into 320 × 180 by default, optional 640 × 360. Preserve aspect with black padding. Map the fixed canvas to normalized Show space using the existing Y convention. Never refit each frame to its visible subject.
2. Compute 8-bit luminance, Gaussian blur sigma 1 px (0–3). Outline and Colour Outline use Canny thresholds 40/100 by default, user high 1–255 and low 40% of high. Silhouette uses luminance ≥128 and exterior connected boundaries. Black input always returns a blank.
3. Trace eight-connected boundaries in scan order. Discard components below 6 analysis pixels, degenerate paths and nonfinite coordinates. Cap work at 4,096 components and 100,000 traced vertices. Exceeding either produces a diagnosed blank. Simplify with Ramer–Douglas–Peucker at 1.25 px (0.25–8), retaining endpoints and closure. Rank by descending arc length, then scan index. Keep at most 32 paths.
4. Match paths greedily by nearest centroid within 8 analysis pixels and length ratio 0.5–2, breaking ties by prior ID. Preserve direction and align closed starts where compatible. Default stability blends 25% previous coordinates only for matched equal-size vertex lists, range 0–50%. Never carry unmatched paths forward. Reset when mean absolute luminance change exceeds 64/255. Test fast cuts and genuine movement. Tune only against recorded fixtures.
5. Colour Outline samples the brighter adjacent side of each edge and uses a representative source RGB per path, consistent with Polyline colour. Use the median-luminance sample with scan-order ties. Monochrome uses source luminance. Black stays blank. Never boost saturation or brightness automatically. Show simplified colour in the preview.
6. Adapt paths to the existing Show renderer in memory. Preserve blank travel between paths. Inspect actual emitted length including jumps, rounding and corner points. At over 500 points, remove the lowest-ranked path and rerender, bounded by retained path count. If no path fits, emit a single blank and a budget warning. Never truncate an emitted path or strip blank travel. Check finite bounds and reject invalid results. Report final order because the renderer can reorder and reverse paths.
7. Aggregate input, retained and dropped path counts, final point count, budget blanks, processing time and warnings by frame. Review reduced frames by timestamp. The 500-point maximum is a project design target for this preview, never a physical safety guarantee.

## 4. File conversion first

### Workflow

Clips → Video → File → Choose → Trim → Preview → Convert → Review. Show source and vector preview side by side, scrubber, look, threshold, blur, detail, stability, reset, progress, cancel and warning list. Keep previous successful result separately labelled until a new job completes. Changing settings invalidates an in-flight generation. Do not auto-save.

- Initial candidate is local MP4 containing 8-bit SDR H.264, single selected video stream, no audio, subtitles, playlists or network protocols. Reject unsupported containers/codecs explicitly. Source size cap 512 MiB. First support native selected-file handles. Browser-only sessions get fixture preview and a clear unsupported-file message until bounded upload is designed.
- Use an allowlisted decoder helper with fixed arguments, no shell interpolation, bounded stderr, read-only selected input and no network. Probe within 5 seconds. Validate dimensions during decode. One job per simulator, stream decoded frames, maximum 60 seconds wall time per bake, cancel and reap child within 2 seconds. Limit retained bake bytes to 16 MiB and reject overflow. Do not log private paths or source pixels.
- Selected interval [in, out) must be positive and ≤10 s. Rates 10, 15, 20, 25 default or 30 fps. Generate ceil(duration × fps) samples, maximum 300. Use integer rational comparisons. At in + k/fps choose latest presented frame at or before sample time, last duplicate wins. Decode from preceding keyframe, reorder by presentation time, blank before first valid frame. Reject missing timestamps or premature stream failure. Respect reported final frame duration. Never stretch past EOF.
- Scrub previews may show a clearly marked stateless draft. Final review uses the baked frames in order. Loop, Once then blank, Hold and Ping-pong without repeated endpoints use a private player until T200 is available. Single frame stays stable. Replaying Once starts at zero.
- File gate can ship for simulator review entirely in memory. After T198/T199/T201, add a simulator-only library namespace with a versioned manifest, recipe, source fingerprint, trim, fps, playback, converter version, thumbnail and bounded baked frames. Atomic commit after validation, content-based deduplication, no original movie copied. Revalidate limits on read. Missing original permits playback and prompts relink for editing. Missing bake previews blank. No ordinary show references, live pad assignment or export in this scope.

### Proposed local API

Keep existing origin, host and session checks. Native picker returns opaque session-scoped source IDs. No client filesystem paths, raw URLs or movie-sized JSON. IDs expire on session close. Use existing request-body cap or smaller.

| Request | Success contract |
|---|---|
| POST /api/video/probe | source_id → dimensions, rotation, duration_us, codec, warnings |
| POST /api/video/preview | source_id, at_us, recipe, generation → draft paths and diagnostics |
| POST /api/video/jobs | source_id, in_us, out_us, fps, recipe → 202 and job_id |
| GET /api/video/jobs/{id} | state, processed, total, warnings, optional result_id |
| DELETE /api/video/jobs/{id} | Idempotent cancel, terminal states unchanged |
| GET /api/video/results/{id}/frames/{index} | One bounded frame and diagnostics |
| POST /api/video/results/{id}/save | Simulator library ID only after persistence gate |
| GET /api/video/sources | Available adapters and exact sender IDs after explicit discovery |
| POST /api/video/sources/preview | adapter, sender_id, recipe → preview generation |
| POST /api/video/sources/stop | Invalidate generation, clear buffer, release receiver |

Job state is queued → running → ready, failed or cancelled. Only ready publishes a result. Return stable error code, field and human explanation. Use 403 for isolation failure, 404 unknown ID, 409 busy or stale generation, 413 size limit, 422 invalid media or recipe, 503 missing adapter. Never publish from cancelled work. Serialize file bake and live preview.

## 5. Live Resolume input second

Start with a mock sender replaying file frames through the same converter. Then qualify one actual Resolume sender to simulator preview. [Resolume texture sharing](https://resolume.com/support/en/6/syphonspout) and [NDI output](https://resolume.com/support/NDI_inputs_and_outputs) document sender choices. [LaserOS Cast](https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/) is a visual reference. None establishes the target workstation configuration.

| Confirmed topology needed | First adapter candidate | Qualification risk |
|---|---|---|
| Windows same host | Spout2 | GPU compatibility, texture readback, channel order |
| macOS same host | Syphon | Framework version, GPU surface lifetime and orientation |
| Different hosts | NDI | Runtime licence, discovery, format conversion and latency |

Operator selects the exact sender and starts Preview. Display source, dimensions, incoming and processed fps, dropped count, frame age, conversion p95 and connection state. Never select the first matching display name. A remembered sender requires explicit start.

Receiver → one replaceable pending frame → one conversion worker → generation-checked preview. Release replaced buffers immediately. No blocking on the render thread. Expire from monotonic arrival of the last fresh accepted frame after 250 ms, checked independently of worker progress. Discard late completions. On timeout, disconnect, crash, format error or source change clear pending and displayed data, reset tracking and require explicit restart. Identical pictures with advancing source timestamps are valid stills. A sender repeating stale pixels with fresh timestamps cannot be reliably diagnosed from pixels alone.

## 6. Verification and release boundaries

| Gate | Tests and acceptance evidence |
|---|---|
| Isolation | Exercise every endpoint with permitted, denied and revoked fake capabilities. Output spy stays empty. Cancel mid-read and mid-render. Compare state snapshots and existing SVG, ILDA and Burn goldens. |
| Geometry | Owned synthetic black, moving square, two shapes, red/blue bars, transparent image, tiny dot, dense noise and hard cut. Assert blank black, no lit bridges, no frame-relative zoom, correct colour order, no cut ghosts, ≤500 actual points, repeatable hashes on the pinned platform. |
| File | Ten seconds at 25 fps yields 250 frames. Test fractional trim, VFR, duplicate timestamps, portrait metadata, bad stride, corrupt stream, oversized input, timeout, cancellation, replay and loop boundaries. Review a logo and dancer side by side. Record representative frames and all reduction warnings. |
| Library | Save twice, reopen without movie, simulate interrupted commit, missing bake and relink mismatch. Ensure ordinary shows cannot resolve preview-only items. |
| Live mock | Fake clock at 249 and 250 ms, late worker, duplicate names, sender loss, restart, out-of-order frames, 100 attach/stop cycles. Queue depth ≤1 pending. No stale publication. Equivalent ordered file and mock frames yield matching geometry with identical state. |
| Resolume | Send a known composition with moving time marker, colour bars and hard cuts to the chosen adapter. Compare orientation, colour, motion and loss handling. Record OS, GPU, sender and adapter versions. Require a real sender test for the compatibility claim. Mock results alone cannot close it. |
| Performance | At 320 × 180 target 25 processed fps, p95 conversion <25 ms (15 ms headroom per 40 ms period) and p95 sender-to-preview <100 ms over 30 minutes. Measure with a common clock or synchronized markers, otherwise report receive-to-preview separately. Record RSS, queue depth, drops, p50/p95/max and engine timing against idle baseline. No added engine deadline misses. Repeat 100 bakes and investigate retained memory growth. |

See section 8 for the measured subset and remaining qualification work. Keep ILDA export, AI segmentation, recording, multiple inputs, audio sync, additional codecs and ordinary show integration as open follow-ups.

## 7. Independent verification brief

Before adopting dependencies, record exact versions, upstream links, platform evidence, licence files, transitive components and distribution obligations. The following are hypotheses to verify.

1. Confirm actual sender OS, Resolume edition/version, local versus network routing and representative footage with the operator. Verify current output menu and receiver support against the chosen release. Do not infer Windows LaserOS support from Mac Cast documentation.
2. Check [FFmpeg legal guidance](https://ffmpeg.org/legal.html) against the exact ffmpeg and ffprobe build flags, external libraries, LGPL/GPL/nonfree status, H.264 terms and redistribution plan. An external process does not settle licensing. Verify bounded decoding, rotation and timestamp behaviour on both targets.
3. Evaluate [image](https://github.com/image-rs/image) (candidate MIT/Apache-2.0) and [imageproc](https://github.com/image-rs/imageproc) (candidate MIT) for needed functions, precision, deterministic output and dependency cost before considering OpenCV.
4. Check [Spout2](https://github.com/leadedge/Spout2) and [Syphon](https://github.com/Syphon/Syphon-Framework) exact licences, Rust bridge, GPU readback and maintenance. Check [NDI distribution](https://docs.ndi.video/all/developing-with-ndi/sdk/software-distribution) separately. CueForge’s documented 6.3.2 pin and 1080p BGRX/BGRA limits are precedents only. Never copy another app’s runtime.
5. Measure visual quality and latency on the actual target simulator. Determine whether thresholds, colour sampling, path ordering and stability need revision. Compare file conversion and live preview against the same source. External research cannot certify measurements, safety or operator preference.

## 8. Implementation record

[Run and review](../../tools/video_sim/README.md) · [Acceptance evidence](../verification/video-sim-v1.md)

The proposal above remains the target contract. This section records the implemented choices and deviations for T210–T221. The current branch descends from 27303cb on b37072d. The newer SVG reference is a sibling branch. Existing Show, Burn, safety, shell and server code are unchanged.

### Isolation and scope

- A standalone Tk Clips / Video process owns all state. Its only Rust subprocess is [video_sim](../../examples/video_sim.rs), built as a Cargo example so it does not change the default server binary. It imports the existing Polyline and svg_show_frame. There is no engine object, attach operation, control socket, physical backend instance or route to Apply. The parent project still has hardware dependencies in its normal Cargo graph. Do not interpret simulator isolation as removal of those dependencies from the repository.
- The proposed HTTP routes map to local Session operations in [engine.py](../../tools/video_sim/engine.py). There is no network file API or HTTP upload surface. One revocable session owns its processes and event queue. Revoked sessions cannot publish results. A new operation detaches the old queue. Escape and Space clear only this window. The optional filter comparison is absent. These vectors are pre-filter.
- Python 3.11+ standard library and existing Rust dependencies avoid new packages. Tk is a separate operator window, outside the installed shell. T198, T199 and T201 remain pending. Simulator persistence uses a private format, no shared picker changes. A version 1 JSON record has SHA-256 source fingerprint, recipe, trim microseconds, rate and frames. Each point is [x times 10000, y times 10000, red8, green8, blue8, lit]. First frame doubles as the thumbnail. An atomic same-directory rename commits a validated record. Fingerprints detect mismatch, not authenticity. No independent show files or media IDs are accepted.
- T217 (2026-12-22): saved previews live in `<media dir>/video-sim/`, next to the T198 library but with their own `index.json` (`lasercube-video-preview` v1: name, playback, recipe, source fingerprint, trim, rate, frame and warning counts, converter version). The bake stays the content-addressed `.preview` record, so older files still open. The bake is committed before its index entry: an interrupted save leaves the old index, and the bake is listed again as Recovered. A damaged index is set aside and rebuilt from the bakes; a newer version is refused untouched. Limits: 256 items, 1 GiB. The engine never lists the folder, and the 64 digit ids are not media ids, so shows and pads cannot name a preview.
- Preview uses fixed full-canvas framing, no crop control. Local MP4 decoding uses a selected path with forced MOV demuxer, local protocol, external references off and H.264 software decoder. It accepts 8-bit 4:2:0, presumes SDR for untagged material and relies on FFmpeg for orientation, sample aspect and presentation ordering. Input seeking preserves keyframe preroll and rebases timestamps to the requested trim. The fps filter rounds source transitions up. Malformed timestamps that FFmpeg repairs are not independently diagnosed. Decode only trusted media. Native subprocesses are not a hostile-file sandbox.
- Actual trace uses Sobel nonmaximum suppression and hysteresis, or exterior flood fill for Silhouette. Colour Outline blends luma and peak RGB for detection because a saturated blue test failed at the original luma-only threshold. Contour walking consumes adjacent pixels greedily in deterministic order, splitting branches and limiting each walk to 4,097 samples. Before blur, eight-connected islands of nonzero luminance below six pixels are removed. Walks below six samples are also discarded. A nonblack background can join islands. Matching uses center, length and direction with limited smoothing. No explicit cyclic closed-start alignment. Diagnostics separate source specks, filtered walks, rank drops and budget drops. The existing renderer chooses final travel order. Short contours request three points per rounded-up pixel of total arc length, clamped to 32–500. At overflow the worker retries with 30 fewer requested points before removing the lowest-ranked path. Empty and complexity blanks never retain prior geometry.
- The transient side-by-side file proxy is 160 × 90 RGB (at most 12,960,000 bytes) separate from the bounded 16 MiB stored bake. Live preview takes a single pending replacement and drops late work. A monotonic arrival timeout, stale conversion or size change invalidates preview. Missing, repeated and regressing sender timestamps increment a fallback counter. Arrivals alone cannot distinguish a frozen picture from a still. GUI event scheduling can add delay to visible clearing.

### Transport and independent review

Choose [NDI®](https://ndi.video/) as the first experimental adapter because one receive contract serves both local and network compositions and CueForge provides a reference for frame ownership. This is an engineering choice. The actual sender platform is unknown. NDI® is a registered trademark of Vizrt NDI AB.

- [Resolume output](https://resolume.com/support/NDI_inputs_and_outputs) describes composition sizing and separate screen dimensions. Send a dedicated ≤1080p progressive screen when the composition is larger. The adapter rejects oversized input before copying. [Receiver formats](https://docs.ndi.video/all/developing-with-ndi/sdk/ndi-recv) lists BGRX/BGRA. The bridge requests that pairing and rejects other formats. Its ctypes ABI is referenced against CueForge d63e7c3, src/main/ndiSdkAdapter.ts. CueForge LICENSE identifies MIT. No source or runtime binaries from CueForge were imported. A mock matching our declarations cannot certify the actual ABI.
- [November 2024 agreement §2](https://downloads.ndi.tv/SDK/NDI_SDK/NDI%20License%20Agreement.pdf) contains a conditional 30-day SDK currency clause for releases. [Vendor licensing guidance](https://docs.ndi.video/all/developing-with-ndi/sdk/licensing) directs readers to 6.3.2 terms. Do not pin that reference indefinitely. Recheck applicable terms, release date, permitted use, runtime checksum, vendor links, attribution and redistribution before a product release. [Distribution guidance](https://docs.ndi.video/all/developing-with-ndi/sdk/software-distribution) includes legacy V5 discovery details. We use an explicit trusted absolute path instead of assuming a v6 variable. No DLLs or tools ship here. Do not place DLLs in system directories.
- [FFmpeg licensing](https://ffmpeg.org/legal.html) depends on build configuration. Mickey reported external Homebrew 9.1 with --enable-gpl, --enable-version3, --enable-libx264 and --enable-libx265, no --enable-nonfree flag observed. No FFmpeg binaries are bundled. Distribution, codec patents and H.264 terms remain release questions.
- Unused alternatives checked against upstream repositories: [image](https://github.com/image-rs/image) MIT/Apache-2.0, [imageproc](https://github.com/image-rs/imageproc) MIT, [Spout2](https://github.com/leadedge/Spout2) BSD-2-Clause and [Syphon](https://github.com/Syphon/Syphon-Framework/blob/main/License.txt) BSD-style terms. Verify versions if adopted. Same-GPU routing remains a Spout qualification question. No claim about Windows LaserOS support follows from these sources.
- Target conversion p95 below 25 ms leaves headroom inside 40 ms at 25 fps. The 100 ms sender-to-preview target is separate. The existing 4 ms engine frame budget is unrelated to this detached process. No claim of operating alongside a live engine.
