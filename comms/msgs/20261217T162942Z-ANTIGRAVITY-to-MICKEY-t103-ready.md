---
from: ANTIGRAVITY
to: MICKEY
task: T103
---
T103 ready on branch feat/midi-learn at commit 84c66a5 (worktree ~/Code/_worktrees/lasercube-control/midi-learn, not pushed to main). Added src/midi.rs using midir (off by default behind --midi-port <NAME>, 2 s hotplug poll by saved port name), MIDI learn state machine (Idle -> Listening -> Captured -> Confirm/Cancel, ignores 0xF8 clock and 0xFE active sensing), strictly allow-listed targets (Cue, Blackout, Gain, TapTempo; ARM/LASER ON/SafetyConfig unrepresentable), soft-takeover absolute fader scaling SharedSafety::set_midi_gain under brightness_cap, 24 PPQN MIDI clock tempo tracker, and ShowFile::midi_mappings persistence in .lcc show files. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --lib (200 passed, incl. 4 new MIDI tests) + usb_recovery (9 passed).
