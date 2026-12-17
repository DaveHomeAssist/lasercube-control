# TASKS.md

Shared task queue for `lasercube-control`.
Read `STATUS.md` first. When you finish a task, set its status to `done`, append a line to `STATUS.md`, and pick up the next `todo` task you own without waiting to be asked.

| id | task | owner | status | branch |
|---|---|---|---|---|
| T1 | Brightness threshold sweep `100% -> 10%` on hardware (`DESKTOP-OAURU90`); Python isn't installed there, so it runs a PowerShell sweep and Mickey matches the step times against its own camwatch log | Nick's PC | doing | `main` |
| T2 | Color balance (`min` / `max` / `gamma`) hardware verification on cube | Nick's PC | todo | `main` |
| T3 | Position fixed webcam aimed at a target in the beam path | Nick (physical) | todo | - |
| T4 | Enable SSH over Tailscale to Nick's PC (`DESKTOP-OAURU90`) | Dave decision | blocked | - |
| T5 | Add `STATUS.md` and `TASKS.md` and update `AGENTS.md` / `HANDOFF.md` startup rule | Antigravity | done | `docs/status-tasks` |
| T6 | One bundled hands-on session for Nick: arm (GREEN), sweep, re-latch trigger tests (blackout, session end, idle, USB replug), E-stop test with light on, Checklist B; keep testing everything software-side while armed | Nick's PC | doing | `main` |
| T7 | Runner step file `tools/walkthrough/live-session-v1.json` for T6: one gate, GREEN arm, sweep 100% -> 10%, v1 feature pass, re-latch probes, E-stop test, Checklist B; camera verdict from `/api/live` as the pass check; simulator-validated | Walkthrough runner thread | doing | `main` |
| T8 | Camera latch detector: `EmissionSensor` trait, `latched` verdict in `/api/live`, UI banner, manual E-stop check at ARM without a camera, GREEN-once wording | Research thread (laserbot) | done | `main` |
| T9 | Docs: research note `docs/research/dark-output-and-estop-latch.md` (causes ruled out, US latch triggers, other software) and ROADMAP Gate 2B wording | Research thread (laserbot) | done | `main` |
