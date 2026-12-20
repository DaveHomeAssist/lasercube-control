# Laser Live Converter V2

Proposed product and engineering specification · 2026-12-20

[Product roadmap](../../ROADMAP.md) · [V1 specification](video-to-laser-v1.md) · [V1 companion](../../tools/video_sim/README.md) · [Verification history](../verification/video-sim-v1.md)

**Release boundary.** Converter V2 includes Phases 1 through 4. Phase 5 belongs to **Converter V2.1**. These are component milestones. They do not set a release date for the host application. This plan adds no hardware permissions and makes no claim of shipped functionality.

## 1. Outcome and scope

Today the file conversion and comparison workflow lives in a separate Python/Tk companion. An operator should be able to drop media into Laser Live, choose a conversion, compare synchronized results, refine geometry, save a reusable clip and export a clean demonstration without Terminal, Python setup or a network connection.

Keep the V1 simulator and comparison fixtures as regression references. Preserve the existing live receiver work separately. V2 covers local files and editable artwork. Live ingestion, device control and changes to show operation are outside this specification.

### Reference workflow

1. Import a transparent ProRes 4444 animation. Inspect metadata and trim the desired section.
2. Compare Original, Alpha Trace, Colour Outline and Centreline on the same frames.
3. Adjust preparation and detail, inspect complexity peaks and review the loop boundary.
4. Promote a result, save the editable project and add a new clip to the library.
5. Export a labeled comparison MP4. Reopen the clip with the source offline and confirm timing, geometry and colours survive.

## 2. Integration into Laser Live

Add **Converter** beside Clips in the existing main navigation. Route File > Import Media, Clips > Create from Media, Forge > Convert Artwork and workspace drag and drop to the same import service. Edit Conversion reopens the linked project. If it is missing, offer relinking and preserve the playable clip.

| Region | Controls and behavior |
| --- | --- |
| Header | Import, Recent, Presets, Compare, Optimize, Save and Export. Keep simulator and actual output state visible. Reserve Batch for V2.1. |
| Source panel | Thumbnail, filename, duration, timebase, dimensions, codec, alpha, colour interpretation, trim, crop, aspect and playback speed |
| Preview | Original, split, wipe, overlay, solo or comparison. Offer full screen, detachable preview and synchronized or independent pan and zoom. |
| Inspector | Mode, threshold, blur, tolerance, stability, colour, optimization and context help. Disable unsupported controls with an explanation. |
| Transport | Play, pause, first, last, frame step, scrub, timecode, frame number, in and out, loop and 10% to 200% preview speed |
| Footer | Job progress, cancel, geometry metrics, warnings, Reset, Save Preset, Convert, Save to Clips and Export |

Fit the window without page scrolling. Use collapsible, resizable panels with internal scrolling, saved layout, high DPI support, dark theme, keyboard navigation, visible focus and text equivalents for status colours. Keep transport available at narrow widths. Scope shortcuts to the focused workspace and preserve emergency controls.

Saving creates a new library asset or explicit version. Open in Forge transfers editable geometry. Create Cue Draft creates an unassigned draft only. Never modify a playing asset in place.

## 3. Release plan

| Version | Phase | Deliverable | Acceptance evidence |
| --- | --- | --- | --- |
| V2 | 1. Integrate V1 | Native workspace, shared engine, MP4, Silhouette, Colour Outline, synchronized comparison and library bridge | Import, compare and reopen a saved clip inside the packaged app without the Python companion. Compare against V1 fixtures. |
| V2 | 2. Professional media | MOV, HEVC, ProRes including alpha, WebM, animated GIF, stills, sequences, SVG, Alpha Trace and Direct Vector | Decode portrait phone footage, a transparent animation, numbered frames and a logo with correct orientation, timing and transparency. |
| V2 | 3. Conversion quality | Monochrome Outline, Centreline, colour sampling, temporal stability, optimization, presets and diagnostics | Record geometry counts, temporal variation, loop transitions and visual review on fixed inputs. Compare before and after on identical timestamps. |
| V2 | 4. Export and interoperability | Native formats, ILDA exchange, SVG, presentation movies, transparent frames and diagnostics | Reopen projects and clips, round trip supported interchange data, check independent readers and play a clean labeled comparison export. |
| V2.1 | 5. Advanced creation | Batch queue, Colour Separation, Motion Trace, Multi Threshold, Artistic, Lottie, keyframes, audio waveform and segmented long clips | Demonstrate each advanced mode, cancel and resume queued work, verify keyframe and audio alignment, and process long sources with bounded memory. |

**Priority key.** P0 is required for V2. P1 is expansion work evaluated for V2.1. P2 is exploratory. Phase 5 remains in V2.1 even where the architecture anticipates it earlier.

## 4. Import contract

Inspect actual stream type, decoder availability, dimensions, timestamps, colour metadata, orientation and alpha before conversion. Show actionable errors for unsupported combinations. Never infer support from an extension alone. Verify bundled decoder availability and redistribution terms on macOS and Windows.

| Media | P0 | P1 | P2 |
| --- | --- | --- | --- |
| Video containers | MP4, MOV, WebM, animated GIF | MKV, AVI | TS, M2TS, MXF |
| Video codecs | H.264, HEVC, ProRes Proxy/LT/422/HQ/4444/4444 XQ, VP8, VP9, GIF | AV1, QuickTime Animation, DNxHD, DNxHR | FFV1 |
| Still images | PNG, JPEG, WebP | Animated WebP, TIFF, BMP, HEIC/HEIF | OpenEXR, flattened PSD |
| Vector | SVG | SVGZ, DXF, vector PDF pages, PDF compatible AI, Lottie, declarative animated SVG | Sandboxed EPS |
| Sequences | Numbered PNG and JPEG | TIFF and SVG sequences | EXR sequences |
| Laser and project | ILDA .ild, native clip, conversion project and preset | Additional compatible interchange profiles | Evaluate on demand |

- Honor variable timestamps, rotation, pixel aspect, GIF disposal and frame delays. Preserve alpha for supported streams. A decoder that drops required alpha must report the loss before conversion.
- Detect numbered sequences, show range and gaps, ask for frame rate and allow hold, skip or stop on missing frames. Preserve frame numbering and support reverse, loop and ping-pong.
- Preserve paths, curves, line segments, transforms, colours, grouping and layer names where available. Offer stroke, outer boundary and internal contour handling. Warn about unsupported features before flattening.
- Disable scripts, external references, network access and executable objects. Bound decompression, image dimensions, parser recursion, frame counts and memory. Handle malformed files without losing work.

## 5. Preparation and conversion

Decoding reconstructs source frames. Vectorization extracts editable geometry. Direct Vector parses existing paths. Optimization prepares geometry for clip storage. Encoding compresses rendered preview frames for a movie export. Keep these operations independently testable.

**Time.** Trim using an inclusive start and exclusive end. Support source matching, custom 1 to 60 fps, rational rates, normalized variable timing, reverse, speed, loop, ping-pong and freeze. Sample all panels from one source clock. Keep conversion sampling independent of preview speed.

**Image.** Provide crop, fit, fill, aspect lock, translation, rotation, flip, scale, perspective and region of interest. Offer brightness, contrast, gamma, exposure, levels, saturation, blur, sharpening, denoise, inversion, background keying, colour isolation and alpha inversion. Respect full and limited ranges, sRGB and Rec. 709. Handle straight and premultiplied alpha, provide explicit HDR tone mapping and flag unknown colour interpretation.

| Mode | Intended source | Operator controls and expected result |
| --- | --- | --- |
| Silhouette | Dancers and objects on simple backgrounds | Threshold, inversion, minimum area, holes, largest object, smoothing and stability determine retained boundaries. |
| Colour Outline | Animation and coloured edges | Contrast, sensitivity, luminance, saturation, sampling, palette and smoothing retain representative edge colours. |
| Monochrome Outline | Logos, drawings and architecture | Automatic or manual edge detection, inversion and a single chosen colour. |
| Alpha Trace | Transparent video and PNG | Trace opacity with adjustable cutoff and edge cleanup. Ignore hidden RGB in fully transparent areas. |
| Centreline | Handwriting and neon strokes | Reduce a thick stroke to a central path. Control spur removal and preserve meaningful junctions. |
| Direct Vector | SVG and supported artwork | Preserve native geometry and allow explicit fill interpretation without an unnecessary raster pass. |
| Colour Separation (V2.1) | Branded graphics and cartoons | Detect or select a palette and expose independently editable colour regions. |
| Motion Trace (V2.1) | Moving subjects | Use frame differences or a background reference and adjustable motion sensitivity. |
| Multi Threshold (V2.1) | Portraits and tonal images | Extract independently adjustable contours at several brightness levels. |
| Artistic (V2.1) | Abstract graphics | Offer polygon reduction, continuous line, sketch, wireframe, echoes and contour layering before validation. |

## 6. Comparison and presentation

Choose two, three or four panels. Default to Original, Silhouette and Colour Outline. Allow different modes, multiple presets of one mode, before and after optimization, or geometry versus simulation. Lock a reference, copy parameters, adjust panels independently and promote one result without destroying alternatives.

Decode each requested timestamp once. Each panel reports its source frame, settings, points, paths and warnings. During a slow conversion show pending state instead of silently mixing frames. Compare first and last frames for loop continuity. Support frame stepping, linked zoom, solo and clean display. Export a still or movie using the same timeline.

**Client view.** Show synchronized results with legible titles, optional Laser Live branding and optional statistics. Exclude operator controls, desktop content, paths, device identifiers and unrelated notifications. Render from the internal compositor.

## 7. Optimization, diagnostics and presets

Offer Automatic, Preserve Detail, Simplified, Smooth Motion, Preserve Colour and Custom. Remove duplicate points and small contours, simplify curves, preserve corners and colour transitions, merge compatible paths, order paths, identify overlaps and reduce disconnected travel. Match paths across frames without suppressing intentional motion. Report discontinuities at cuts and loop boundaries.

Display source and converted frame counts, mean and peak point counts, mean and peak path counts, filtered contours, review counts, elapsed time, mode and settings. Mark missing geometry, complexity peaks, sudden changes and processing failures on the timeline. Selecting a warning seeks to its frame and explains the cause.

Distinguish preview available, incomplete, unsupported, geometry warning, review required, validated for storage and output validation required. Storage validation establishes file integrity only.

Ship resettable presets with source guidance. V2 includes Clean Logo, Neon Logo, Dancer, Transparent Animation, Music Video, Signature, Architectural, Line Art, Minimal and Smooth Loop. V2.1 adds Cartoon, Moving Subject, Portrait and Abstract. Save custom presets without media or device state.

## 8. Export contract

| Destination | Required behavior |
| --- | --- |
| Laser Live | New clip, new version, editable project, preset, Forge geometry or unassigned cue draft |
| ILDA | Import and export a frame, selected range or animation. Offer 0 and 1 indexed 3D and 2D, 2 palette records, 4 and 5 true colour 3D and 2D. Default to 5 for compatible 2D readers. |
| Editable artwork | SVG frame, SVG sequence, structured JSON, transparent PNG and PNG sequence. DXF is P1. |
| Presentation | MP4/H.264, MOV/ProRes 422 and 4444 with alpha, WebM and animated GIF. Offer original, simulation, comparison, optimization, transparent and technical layouts as supported. |
| Analysis | CSV per frame and JSON report with source properties, engine version, settings, warnings, statistics and reproducibility data |

Preserve coordinates, colour and blanking during ILDA exchange. Check ranges and declared record lengths. Disclose losses and supply timing metadata separately when interchange cannot carry it. Verify with independent readers. Never silently discard alpha or overwrite a file. Stage exports before finalizing and leave existing outputs intact on failure.

**Movie presets.** Quick Share 1280 × 720 at 30 fps, Full HD 1920 × 1080 at 30 or 60, Portrait 1080 × 1920 at 30, Square 1080 × 1080 at 30, UHD 3840 × 2160 at 30 and Production Alpha at source or custom settings. Allow optional synchronized source audio for authorized presentations. Default to silent export. Keep audio out of geometry generation.

### Proposed native formats

Confirm extension conventions before implementation. All schemas require a version, migration tests and explicit rejection of unsupported future versions.

- **.llconv** stores a manifest, source reference and fingerprint, optional embedded source, settings, optimization, timeline, presets, thumbnails, cached geometry, diagnostics and engine version. Support relative paths, relinking, undo history, autosave and recovery. Invalidate caches when inputs change.
- **.llclip** stores ID, name, duration, frame timestamps, geometry, colours, loop behavior, thumbnail, provenance and storage validation. Playback must work without source media or the converter.
- **.llpreset** stores versioned conversion settings portable across installations. Exclude media, machine paths, hardware permissions and armed state from presets. Never serialize hardware authorization into content.

## 9. Engineering design

Reuse the host UI, existing geometry types, clip library, Forge and simulator. Extract the V1 Rust worker into a shared engine with a managed FFmpeg adapter. Retain the Python companion as a development oracle until fixture parity is established. Package and test all runtime dependencies offline.

| Proposed Rust area | Responsibility |
| --- | --- |
| converter/media | Probe, decode, image sequences, vector parsers and capability checks |
| converter/processing and modes | Colour, alpha, preparation, time sampling and conversion strategies |
| converter/geometry | Editable paths, simplification, matching, stabilization and frame assembly |
| converter/jobs | Progress, cancellation, queue, bounded caches and resource scheduling |
| converter/project and presets | Persistence, migration, relinking, undo and recovery |
| converter/export | Native, ILDA, artwork, reports and preview encoders |
| converter/validation | Schema integrity, geometry warnings and import diagnostics |

Keep decoding and conversion off playback and hardware threads. Use bounded queues, incremental reads, configurable concurrency and cancellable workers. Prioritize visible previews, cache intermediate stages by input fingerprint, timestamp, parameters and engine version, and discard stale completions. Preserve the last completed result on cancellation. Recover from a decoder failure without losing project state. Defer background processing when playback is under pressure.

### Performance targets

Benchmark on documented Mac and Windows reference machines. Record CPU, GPU, memory, build, source codec, resolution, analysis width, cold or warm cache and repeated timings. Targets are provisional.

| Operation | Target |
| --- | --- |
| Open workspace / inspect ordinary local media | Under 500 ms / under 2 s |
| First draft / cached parameter change / cached scrub | Under 1 s / 150 ms / 100 ms respectively |
| Cached comparison | Sustain 30 fps for a 30 fps reference preview |
| Cancel acknowledgement | Under 500 ms |
| Ten seconds of 1080p reference footage | Under 15 s at Standard analysis width |
| Standard source and selected interval | Up to 4K and 60 seconds. V2.1 adds segmented extended conversions. |
| Analysis widths | Draft 160, Standard 320, High 640, Fine 960, Ultra 1280 pixels |

Keep source dimensions, analysis width, presentation size and geometry complexity independent. Preflight storage and memory. Report resource constraints before expensive processing.

## 10. Output isolation

The converter may inspect, simulate, compare, save and export. It must have no device handle, arming API, direct DAC path, projector configuration controls or permission to bypass blackout, locks or validation. A conversion must never open a show, trigger playback, replace active content or change physical limits.

The only playback route is a saved clip selected separately by an operator through the existing authorization, validation and output pipeline. Imported files cannot grant output authority. Simulator results do not establish physical safety. Verify isolation with mocked interfaces and offline tests.

## 11. V2.1 scope

Phase 5 adds batch jobs, the four advanced modes, Lottie, long conversions, parameter keyframes, audio waveforms, mute and solo, timeline markers and timecode selection. Evaluate beats, BPM grids, marker segmentation and external timing import separately. Preserve a common source clock through trimming, retiming and segment boundaries. No Phase 5 feature gates V2.

## 12. Verification and release gates

Retain LL-VD-001 and LL-VD-002 with their existing expectations. Use new namespaced fixtures for dancer, transparent logo, thick handwriting, multicolour animation, portrait HEVC, ProRes alpha, numbered PNG, complex SVG, variable delay GIF, ILDA, corrupt input, long 4K source and seamless loop. Add a moving subject on a static background for V2.1. Use rights-cleared inputs with recorded fingerprints and expected results.

V2 acceptance requires recorded evidence for every item below.

- [ ] Packaged macOS and Windows apps open Converter offline without Python or manual setup.
- [ ] All P0 containers, codecs and image paths pass representative compatibility tests. Unsupported variants fail clearly.
- [ ] Six V2 modes pass regression tests for geometry, alpha, colour, orientation, timing and repeatability.
- [ ] Comparison panels stay synchronized during seek, playback, trim, loop and export.
- [ ] Operators can edit settings, reset presets, reopen projects, relink media and play saved clips with the original source unavailable.
- [ ] ILDA round trips preserve supported records and pass independent reader checks. SVG and presentation exports reopen with expected dimensions and timing.
- [ ] Clean demonstration exports contain no desktop content, operator controls or private paths.
- [ ] Cancellation, malformed media, memory pressure and decoder failures preserve completed content and leave playback responsive.
- [ ] Mocked playback tests show zero converter device calls, cue activations or changes to output authorization.
- [ ] Measure performance on both platforms and record any approved exceptions. Verify layout, keyboard access and focus at supported window sizes.
- [ ] Deliver operator instructions, example media and a compatibility matrix with documented format limitations.
