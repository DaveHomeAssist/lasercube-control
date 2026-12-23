# Media browser, content tabs and desktop import (T257 to T259)

Simulator only, Linux container, 2026-12-23. No cube, no `--allow-usb`.

| Check | Result |
|---|---|
| `cargo clippy --all-targets` | 0 warnings |
| `cargo test` | all pass, 0 failed |
| `node scripts/media_acceptance.js` | 46 of 46 ([log](media_acceptance.txt)) |
| `node scripts/ui_acceptance.js` | 205 of 205 ([log](ui_acceptance.txt)) |
| `text_acceptance.js`, `video_acceptance.js` | 36 of 36, 44 of 44 |
| `timeline_acceptance.js`, `report_acceptance.js`, `show_file_check.js` | 53, 34 and 11, all pass |

The folder drop is a real drag of a folder from disk, sent through Chromium's
own drag path. The system folder dialog of the packaged Mac and Windows apps
has not been opened by a person yet.
