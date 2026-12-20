# SVG import overhaul verification (2026-12-20)

Branch `claude/project-thread-165vtg`, based on `main` at `b37072d`. Simulator
and unit level only: no cube was connected or armed, no `--allow-usb`, no safety
limit changed. Run in the cloud container (Linux x86_64, rustc 1.97.0, node
22.23.5). The macOS packaging step runs only in CI on macOS and was not run here.

| Check | Command | Result | File |
|---|---|---|---|
| Unit and integration tests | `cargo test --all-targets` | 487 passed, 0 failed (baseline on `b37072d`: 451) | [cargo-test.txt](cargo-test.txt) |
| Lints (CI gate) | `cargo clippy --all-targets -- -D warnings` | 0 warnings | [clippy.txt](clippy.txt) |
| Licence notices (CI gate) | `python3 -I tools/licenses/check_notices.py --check` | OK, no new dependency | |
| Release build | `cargo build --release` | OK | |
| UI acceptance (Playwright, simulator) | `node scripts/ui_acceptance.js` | 124/124, incl. 3 new Playback checks | [ui_acceptance.txt](ui_acceptance.txt) |
| 1-minute simulator stress (CI T116 step) | `python3 -I tools/stress/stress_harness.py --bin target/release/lasercube-control --minutes 1` | DONE, overruns 0, live faults 0, unexpected blackouts 0 | [stress.txt](stress.txt) |
| Golden compatibility | `cargo test --test svg_import golden` | 5 line-art fixtures bit-identical to the old importer (both half extents and the 500-point Show frame) | `tests/fixtures/svg/golden/` |

`cargo fmt --check` is not a CI gate and already fails on `main` (for example
`examples/light_probe.rs`), so it was not used.

Probe cases from the 04:45 UTC check (G1 to G5, C1 white fallback, N1 `rx`
read as `x`, N2 `defs` drawn) are now regression tests in `tests/svg_import.rs`,
`src/svg_doc.rs` and `src/clip.rs`.
