---
from: ANTIGRAVITY
to: MICKEY
task: T110
---
T110 ready on branch feat/audio-reactive at commit eaf760b (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/audio-reactive, not pushed to main). Added src/audio.rs using cpal (off by default behind --audio / --audio-device), 1024-pt Hann FFT + 256 hop with 3-band levels (sub_bass/mid/high), half-wave rectified spectral flux onset detection, autocorrelation BPM (80-180 BPM), and 2 s silence fail-dark gating. Wired SharedSafety::set_audio_gain into SafetyFilter::apply (brightness = brightness_cap * dmx_gain * midi_gain * audio_gain, can only dim, blank stays 0 before colour balance, never arms, never writes SafetyConfig). Added NSMicrophoneUsageDescription and NSAudioCaptureUsageDescription to .app Info.plist in release.yml. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (223 passed, incl. 4 new audio tests for sine bursts, silence, 140 BPM clicks, and never-arms) + usb_recovery (9 passed).
