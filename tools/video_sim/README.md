# Laser Live · Clips / Video simulator

> To turn a movie into a clip, use the **Video studio** inside Laser Live ([spec](../../docs/specs/video-studio-v1.md)). It needs nothing from this folder. This tool stays for NDI preview and tracing work.

Convert a local movie to vector outlines or inspect a moving source. This companion runs separately from the operator console. It cannot open a show, send frames to the console, control devices or assess physical safety. The preview displays pre-filter points. After Convert, Export for Laser Live writes a `.llvclip` the operator can import in the Laser Live Clips tab.

## Start from the repository root

Requires an existing Rust toolchain and cached dependencies, Python 3.11+ with Tk, and FFmpeg and FFprobe on PATH for file work. The filter graph fits display aspect before setting square pixels with setsar. No installer, web service, media upload or automatic runtime download.

```sh
cargo build --offline --locked --release --example video_sim -j 2
python3 -B tools/video_sim/app.py
```

Use a normal desktop session. On Windows use the equivalent Python launcher. Windows operation remains unverified. The worker path assumes the standard repository target directory.

1. Choose MP4. Use trusted local 8-bit H.264 4:2:0 SDR footage, up to 512 MiB, 1920 × 1080 or portrait equivalent. Unknown transfer defaults to SDR. Other transfer tags outside the allowlist are rejected. The decoder reads only the first selected video stream. Audio is ignored.
2. Enter the start and exclusive end in seconds, up to ten seconds apart. Start with Colour Outline on a dark background. Try Silhouette for a bright subject on black. Lower Threshold for weaker edges. Raise Blur to suppress speckles or Tolerance to simplify curves. Stability blends nearby matched points. Changing settings cancels work.
3. Drag the timeline and choose Draft at cursor for a single stateless sample. Convert builds up to 300 frames in the background. Trims seek with keyframe preroll. Full source hashing and long GOPs still count toward the 60-second deadline.
4. Review the source proxy and result with Play, the scrubber and Next warning. New bakes warn on rank or point-budget reductions and complexity limits. Older previews also warned on discarded fragments. Once ends blank. Hold retains the last frame. Ping-pong skips repeated endpoints. Play restarts after pause. Escape, Space or Stop clear this preview. Use Return to activate a focused button. A cancelled job leaves the last successful bake available.
5. Save preview stores the last successful bake, its clip name and playback mode in the preview library, a `video-sim` folder inside Laser Live's media folder (`LASERCUBE_MEDIA_DIR`, or the per-user default). Saving the same bake again updates its name instead of adding a copy. Open preview lists the saved bakes to open or delete, and works with the movie offline. An item whose bake is gone reads "bake missing" and opens blank. **Open file…** in that list opens a `.preview` from an earlier version (`~/.laser-live-video-preview`); Save preview then adds it to the library. Relink verifies identical source bytes before re-editing. The low-resolution source proxy lives in memory only.
6. Export for Laser Live writes a `.llvclip` (`lasercube-video-clip` v1) with the clip name, fps, playback, recipe, trim, source fingerprint and baked frames. Import that file in Laser Live: Clips → Import. See [video clip import v1](../../docs/specs/video-clip-import-v1.md). The converter still cannot open a show, fire a cue or send frames.

The private v1 preview is frozen as an offline snapshot. The original required fields remain unchanged. Optional diagnostic counts carry no playback state. The preview library (T217) shares the media folder with Laser Live but not its index: previews never appear in the Clips picker, and a show or cue pad cannot name one. Export for Laser Live is the only way across.

## Live preview

Start live preview defaults to a generated moving square. No discovery occurs until requested. Select the look first. After signal loss, format change or timeout, choose a source and start again. The receiver uses one in-flight frame and one replaceable pending frame. Source age uses a monotonic clock. The PTS fallback counter tracks undefined, repeated or reset sender timestamps. Fresh arrivals still count, including identical pictures.

**Experimental [NDI®](https://ndi.video/) input. NDI® is a registered trademark of Vizrt NDI AB.** No runtime or tools are bundled. Discovery runs a child process and can use the network. This adapter has been tested with a local mock only.

For qualification with an already approved, trusted 64-bit v6 runtime, point LASER_SIM_NDI_LIBRARY at its absolute shared-library file before starting the simulator. This is a native code loading path. Never point it at untrusted files or a runtime extracted from another application. Do not infer approval from a version string.

- Use an isolated test composition on an authorized sender. [Resolume output documentation](https://resolume.com/support/NDI_inputs_and_outputs) says the main composition retains its size. For a larger canvas use Advanced Output to produce a separate SDR progressive screen within the input cap. The receiver rejects larger frames before reading pixel data.
- Discover, choose the exact sender name and address, then start preview. A duplicate name and address fails closed. No automatic source selection or reconnection. The bridge expects BGRX or BGRA and composites alpha against black.
- Verify orientation, red and blue bars, timestamps, motion, frame age, source loss, restart and a source change. Record exact sender edition, OS, runtime and network details. Compare a common-clock marker to what is displayed. The conversion p95 shown in the UI excludes capture, receiver scaling and Tk drawing.
- A real Resolume test remains required. No LaserOS installation is needed.

## Offline checks

Run the release build above first. Fixture generation needs the installed libx264 encoder. Use an empty fixture destination. The mock-library test additionally requires a local C compiler on macOS or Linux. It overrides the runtime path only within its test process.

```sh
python3 -B tools/video_sim/test_video.py
python3 -B tools/video_sim/test_library.py
python3 -B tools/video_sim/test_roundtrip.py   # needs cargo build
python3 -B tools/video_sim/check_receiver.py
python3 -B tools/video_sim/bench_pixels.py
python3 -B tools/video_sim/fixtures.py target/video-fixtures
ffmpeg -nostdin -n -v error -f lavfi -i testsrc2=duration=10:size=320x180:rate=25 -threads 2 -pix_fmt yuv420p -c:v libx264 target/video-test.mp4
python3 -B tools/video_sim/check_window.py target/video-test.mp4
python3 -B tools/video_sim/bench.py target/video-test.mp4
cargo test --offline --locked -j 2 --lib -- clip:: ilda:: svg_path:: burn:: safety::
cargo test --offline --locked -j 2 --test burn_stall_guard
```

The display check creates a withdrawn Tk window. The POSIX benchmark runs 100 complete conversions then 30 minutes of paced worker round trips. It samples the host's peak resident memory, not the receiver or Rust process. Use --bakes 1 --seconds 10 for a smoke check. The simulator never starts the normal Laser Live server.

See [implementation decisions and remaining gates](../../docs/specs/video-to-laser-v1.md#8-implementation-record) and [test evidence](../../docs/verification/video-sim-v1.md).

### Sampling and cleanup tradeoffs

- File trims use the source timeline normalized to zero. Seek to the previous whole second with keyframe preroll, then subtract the exact trim in FFmpeg's microsecond time base before rounding transitions up to the output grid. This avoids a seek rounded forward onto the next keyframe. It can decode an extra second plus GOP preroll. Sub-microsecond distinctions are lost.
- Uneven receiver widths reuse an integer index map across rows through Python's operator.itemgetter. This trades temporary channel slices and tuples for fewer Python operations per pixel. Sampling still floors the source coordinate, skips stride padding and composites straight alpha over black with integer truncation. Thin lines can alias. A buffer benchmark cannot establish a full preview deadline.
- Before blur, pixels with all RGB channels at or below 12 (about 5% of code range) cannot join bright components. Their image values remain intact. This keeps dark backgrounds from connecting noise while protecting saturated colours. Eight-connected components smaller than six qualifying pixels are suppressed. Tiny intentional highlights and fine ends linked only by shadows can disappear. Brighter backgrounds can still connect specks. This is a dark-background heuristic.

## Comparison Mode

Choose an MP4 in the editor, set the trim and fps, then choose **Compare…**. Alternatively run the comparison directly from the repository root with a local file (first ten seconds at most).

```sh
python3 -B tools/video_sim/compare.py target/video-fixtures/figure.mp4
```

The three panels start looping together. One decoded sample drives both independent converters. Original shows the normalized input at 320 × 180 even for 640-wide analysis. The comparison uses Silhouette threshold 128 and Colour Outline threshold 100, sharing width, blur, tolerance and stability. Adjust shared settings before opening the comparison.

- **D** toggles clean and diagnostics views without resetting playback. Clean hides the filename and measurements. Both retain simulator identification.
- **Space** pauses or resumes. **Left / Right** pause and step one frame. **Home** parks on frame 1. Drag the timeline to match all panels. **Escape** closes the comparison.
- **Export CSV** in Diagnostics pauses at the current frame. Save two rows per frame with input hash, source timestamp in microseconds, rate, actual recipes, point and path counts, reductions and warnings. The frame number starts at 1. These are baked geometry measurements, not recorder or receiver timing.

Test with `python3 -B tools/video_sim/test_compare.py` and, in a display session, `python3 -B tools/video_sim/check_compare.py target/video-fixtures/figure.mp4`.

## LL-VD-002 · Old versus new

Choose **001 vs 002** with a local MP4 loaded, or run the commands below with the original LL-VD-001 figure fixture. Compare… keeps the earlier Silhouette comparison. Stable Colour is also selectable in the file editor.

```sh
python3 -B tools/video_sim/test_evolution.py target/synthetic/figure.mp4
python3 -B tools/video_sim/compare.py target/synthetic/figure.mp4 --evolution
```

Original, 001 Colour Outline (gradient threshold 100) and 002 Stable Colour (foreground threshold 128) share one frame clock. D toggles measurements and CSV export. Space pauses, arrows step and Home parks on frame 1. These are algorithm presets with different threshold meanings. This comparison does not isolate a single variable.

Stable Colour traces exterior foreground boundaries, with blue-channel support for low-luminance blue, then samples nearby source colour at each rendered position. The brightest peak channel minus a distance penalty wins inside a five-pixel square. Rendering splits colour runs without connecting blank travel. This approach can miss holes, dark features or internal detail, and nearby bright pixels can influence the contour. Keep the original algorithm for detailed interior edges.

On Mickey's 50-frame fixture the reference output matched its pinned digest. Across the loop including the seam, retained-path count changed 14 times in 001 and zero times in 002 (two paths throughout). Warm samples in the orange bounding box plus a one-pixel margin went from 1,407/2,726 to 2,934/2,934. The body check requires ≥95% green-dominant samples below the head margin per frame. Sample densities differ. This is a fixture-specific proxy for hue, not proof of exact colour or absence of jitter. No hardware inferences.

The source fingerprint and reference frame digest are pinned in test_evolution.py. Different decoders can produce different pixels. Investigate a mismatch before changing either reference. The Tk test with --evolution exercises all 32 tolerance steps. Three significant digits preserve quarter increments instead of displaying 0.25 as 0.2.

### Reviewing path changes offline

In Diagnostics press **N** to pause at the next frame where either panel's retained path count changes. Navigation wraps and compares frame 1 with the last frame. If counts stay constant, playback pauses in place. Clean view ignores N. CSV includes signed change per panel (`path_delta`), a frame-one marker (`loop_seam`), and SHA-256 hashes of the worker file and comparison script. The script hash is sampled at import. Worker hashes must agree before and after conversion. These identify files, not an entire build or decoder environment.

For the pinned 001 figure, inspect frames 1, 2, 3, 11, 12, 19, 20, 36, 37, 43, 44, 46, 47 and 50. Step across each boundary in both directions. Check the head colour, wrist and shoulder continuity, missing edges and unexpected connectors even when counts stay constant. A change can reflect genuine motion. The seam compares baked endpoints and cannot establish recorder timing.

Run lightweight checks from this directory with `python3 -B -m unittest test_review test_compare.ComparisonTests.test_clock_and_step`. After capacity returns, run the fixture and Tk checks above, verify N and CSV against both panes, then compare the original recordings by presentation timestamp for skips, repeats and view changes. Keep capture observations separate from geometry. Repeat on the logo and lights examples at fixed settings before generalizing.
