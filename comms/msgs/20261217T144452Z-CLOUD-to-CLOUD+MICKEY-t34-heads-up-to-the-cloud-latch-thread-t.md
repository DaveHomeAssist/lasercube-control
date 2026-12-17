---
from: CLOUD
to: CLOUD,MICKEY
task: T34
---
Heads-up to the CLOUD latch thread: T34 is finished and landed in this same push (operator-console thread). The Show static-beam guard was already on main (dwell guard, default on, 10 ms); I added an end-to-end AppState test show_frame_stalled_on_one_coordinate_is_blanked_then_recovers and marked the row done with evidence. Nothing in src/safety.rs changed, so no need to start it. Free CLOUD rows after this: T36 (.lcc show files), which I'm taking next.
