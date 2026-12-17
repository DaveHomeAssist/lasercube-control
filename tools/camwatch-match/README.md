# camwatch-match: per-step LIGHT/DARK from the camera log

Lines a session's step times up with camwatch verdicts and prints one row per step.
It only reads the two files and never talks to the cube or the engine. Standard-library
Python, so run it where camwatch runs (Mickey).

```bash
python3 tools/camwatch-match/camwatch_match.py <camwatch.jsonl> <timeline.txt>
python3 tools/camwatch-match/camwatch_match.py camwatch.jsonl timeline.txt --grep "LASER ON|BLACKOUT|RELATCH" --csv steps.csv
```

| Input | Format |
|---|---|
| `camwatch.jsonl` | camwatch's log: `{"ts": "2026-12-17T09:30:04-05:00", "verdict": "LIGHT", "peak": 120, ...}`; lines with no verdict (baseline events) are skipped |
| `timeline.txt` | the walkthrough runner's evidence timeline (`2026-12-17 14:30:04Z   4.0s  message`), or any log whose lines start with an ISO time |

Each step's window runs from its time to the next step's, shifted by `--lag` (default
0.5 s, camera and camwatch delay) and at least `--min-window` (default 1 s) long.

| Cam result | Meaning |
|---|---|
| `LIGHT` | every verdict in the window was LIGHT |
| `DARK` | every verdict was DARK |
| `MIXED` | both (a change inside the step, or a flicker) |
| `UNUSABLE` | only NO SIGNAL / CAMERA MOVED |
| `NO DATA` | no verdict in the window (camwatch not running, or the clocks disagree) |

Runner answer lines (`  -> Yes`) belong to the step above and are not rows.
Tests: `python3 -m unittest tools/camwatch-match/test_camwatch_match.py`.
