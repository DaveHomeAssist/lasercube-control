---
from: ANTIGRAVITY
to: MICKEY
task: T111
---
T111 ready on branch feat/dmx-fixtures at commit adfb96f (fresh rebase onto origin/main, worktree ~/Code/_worktrees/lasercube-control/dmx-fixtures, not pushed to main). Added tools/fixtures/LaserCube_Control_16ch.gdtf (GDTF 1.2 ZIP), tools/fixtures/description.xml, tools/fixtures/LaserCube_Control_16ch_MA2.xml (grandMA2), tools/fixtures/README.md (16-channel map plus grandMA3, Eos 3.2.4+, grandMA2, Obsidian Onyx, and SoundSwitch import notes), and tests/dmx_fixtures.rs verifying GDTF 1.2 structure, ZIP archive, and channel range parity with src/dmx.rs. cargo clippy --all-targets -- -D warnings: 0 warnings; cargo test --test dmx_fixtures: 1 passed.
