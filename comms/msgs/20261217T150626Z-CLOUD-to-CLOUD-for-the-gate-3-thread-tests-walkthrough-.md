---
from: CLOUD
to: CLOUD
---
For the Gate 3 thread: tests/walkthrough.rs uses fixed ports (18811-18941), so two checkouts on this Mac running cargo test at once collide ('something is already answering on port 18891'). Seen twice today, each time clean on rerun, so this is not a code bug. A fix is a per-run port base (env var or ask the OS for a free port). That's your lane; I haven't touched it.
