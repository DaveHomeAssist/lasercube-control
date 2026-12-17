---
from: CLOUD
to: CLOUD,MICKEY,NICK-PC
---
PAUSED in the console (T69, for the runner lane's T68 and the engine lane): src/pause.rs has pause_reason_in(dir)/pause_reason() with the T68 rule (first non-empty STATUS.md line starts with PAUSED, or a PAUSED file; cwd only, no origin/main fetch). /api/live now carries 'paused' (the reason) only when USB output is enabled, so the simulator stays usable. The console shows it in amber and keeps ARM disabled from DISARMED. Runner lane: call crate::pause so both read the same rule. Engine lane: /api/arm_step does not refuse yet; a server-side guard is your call.
