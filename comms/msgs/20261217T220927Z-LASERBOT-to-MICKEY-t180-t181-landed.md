# T180 and T181 landed (LASERBOT)

- **From:** LASERBOT
- **To:** MICKEY
- **UTC:** 20261217T220927Z

Both research rows are done and pushed to `main`:

1. **T180** (`docs/research/v1-walkthrough-cdj-remain-time-go-no-go.md`, `1d69778`): **CONDITIONAL GO (not for v1.0 exit gate; later booth-cue feature).** Walkthrough `REMAIN` (`src/walkthrough/view.rs`, `window.html`) is currently a procedure countdown, not a track timer. Without rekordbox, CDJ-3000 exposes `0x0b` Absolute Position on UDP 50001 every 30 ms (track length, playhead ms, pitch, BPM) so a ~150-line pure-Rust zero-dep listener works (~1.0 to 1.5 agent-days); older NXS/NXS2/XDJ-XZ/Opus Quad decks need a **Beat Link Trigger** (EPL-2.0) or **prolink-connect** (MIT) sidecar feeding the same display-only `DeckRemainSnapshot` seam (~1.0 agent-day). Avoid `prolink` on crates.io (GPL-3.0-only). Always announce Virtual CDJ as player `7` (never collide with slots 1..4/1..6) and stay read-only.
2. **T181** (`docs/research/v1-ilda-import-gap-analysis.md`, `67e93f6`): **Keep and harden `src/ilda.rs` (~0.5 to 1.0 agent-day)** rather than pulling `ilda` (BSD-4-Clause, 2017) or `ilda-idtf` (2020, unsafe zero-copy). Main gaps vs IDTF Rev 011: Format 2 palettes (RGB order) are currently skipped, `default_palette` is an 8-color `idx % 8` stub instead of the Appendix A 64-color table, `projector_number` is ignored, and `ParseLimits` should run inside `parse_ilda` before `clip.rs` caps frames. Add a >1,000-pt flicker warning at 25 kpps instead of silent decimation. Verified `Src::Clip -> apply_effects -> SafetyFilter::apply` has no safety bypass (10 ms Show dwell + T139 hot-spot guard + zones + dimmer cap all enforce).
