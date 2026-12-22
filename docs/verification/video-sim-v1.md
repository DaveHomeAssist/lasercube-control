# Video simulator verification · 2026-12-20

Scope: Mickey, macOS arm64, feature worktree based on 27303cb. [Reproduction commands](../../tools/video_sim/README.md). Python 3.15.2 / Tk 9.0, local FFmpeg and FFprobe 9.1, optimized Rust worker, offline locked Cargo build with two jobs. No installation, console attachment, hardware test or output qualification.

| Check | Result |
|---|---|
| Rust release example, rustfmt and scoped Clippy | Passed after correcting a chunk iterator lint. |
| Existing clip, ILDA, SVG, Burn and safety unit selection | 83 passed, 257 filtered. Burn stall integration 5 passed. No full suite or live tests. |
| Python offline suite | 22 passed. Includes 100 synthetic attach/stop cycles with child cleanup, cancel during decode, watchdog, malformed input, stride and alpha, timestamp gaps, off-grid trim, rotation, HDR rejection, lifecycle, preview integrity and mock parity. |
| Withdrawn Tk window | Draft, 250-frame conversion, playback, save, reopen, relink, mock feed, disconnect blanking and cancellation passed. |
| Local C receiver double | Two identical display names with distinct addresses. Selected B, received and displayed 12 red-square frames, then cleared on simulated loss. Tests process wiring and our ABI assumptions only. |
| Fixture review | Generated 50-frame two-letter logo and 50-frame moving figure. Reviewed samples 0, 8 and 20 after H.264 conversion. Logo retained two paths without warnings. Figure Silhouette retained one path throughout. Colour Outline retained 2–6 paths with reduction warnings on 49/50 frames. Outline warned on 50/50. Recognizable samples do not establish motion quality on real footage. |
| Stress | 100 ten-second file bakes at 25 fps, 250 frames each, then 45,000 paced worker round trips in 1,800.005 s. No late completions against the scheduled 40 ms slots. p50 2.859 ms, p95 4.168 ms, max 20.788 ms. Thirty host peak RSS samples all 126,042,112 bytes. |
| Repeat after host proxy and validation changes | Further 100 bakes and 250 paced samples. p95 4.042 ms, max 5.177 ms, zero late. Peak host RSS 143,065,088 bytes at start of short timing run. |

Timing starts before writing a predecoded 320 × 180 RGB frame to the corrected release worker and stops after parsing JSON. The fixture repeats ten seconds of FFmpeg testsrc2, default Colour Outline. The 30-minute run used the same worker before additional file UI and host validation changes. These are single-host observations, not a guarantee. Capture, network, UI, full pipeline latency, engine coexistence and sender loss on real installations remain unmeasured. Host high-water samples do not measure the child RSS or prove leak freedom.

## Failures and remaining gates

- Initial saturated-blue test failed under luma-only detection. Colour mode now adds peak-channel contrast. Corrected rotation and HDR fixtures to actually write display metadata and H.264 transfer characteristics. Corrected temporary-path comparison on macOS. All were rerun.
- The first benchmark stopped after 100 bakes when sandbox policy denied ps. Replaced external process sampling with host resource accounting and reran. Initial draft review could leave a busy session and now posts a terminal event.
- T217 done 2026-12-22 in the cloud container (Linux x86_64, FFmpeg from Ubuntu 24.04, no cube). `test_library.py` 11 passed: reopen without the movie, deduplication, interrupted commit, damaged and newer index, missing bake, ids outside the folder, limits. `test_roundtrip.py` 2 passed against a running simulator: the engine does not list saved previews and refuses them on pads and in shows. `check_window.py` passed on Tk under Xvfb: save, list, reopen, missing bake shows blank, delete asks first. Windows and macOS windows were not run. No show or assignment bridge was added.
- T219–T220 use an experimental [NDI®](https://ndi.video/) adapter. NDI® is a registered trademark of Vizrt NDI AB. No approved runtime, exact sender version or Resolume installation was available for qualification. The C double does not exercise vendor code. Verify ABI, licence, topology, orientation, timestamps and signal loss on a separately authorized software sender.
- T221 needs the real sender-to-preview measurement, target-platform performance and engine coexistence evidence. No Windows run. No physical work belongs in these tests.
