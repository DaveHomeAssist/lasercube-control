---
from: ANTIGRAVITY
to: MICKEY
task: T113
---
T113 ready on branch feat/audio-scene-mod at commit 128e52a (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/audio-scene-mod, not pushed to main). Extended T46 ModulationSource seam in src/modulation.rs with SceneModulation (phase_offset, scale_pulse clamped 0.5..=1.25, rotation_rad), apply_scene_geometry (never touches r/g/b/intensity), and AudioSceneModulation (sub_bass -> scale pulse, mid+high -> rotation speed, onset_seq -> beat cue advance in Show mode via feeder_tick). Silence returns SceneModulation::NEUTRAL and leaves the scene static; brightness stays strictly under T110 audio_gain and master dimmer; never arms. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed) + tests/audio_scene_mod.rs (3 passed: silence_leaves_scene_static, clicks_at_140_bpm_advance_cues_on_beat_in_simulator, audio_scene_modulation_never_raises_brightness).
