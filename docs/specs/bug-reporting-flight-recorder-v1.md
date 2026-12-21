# Bug reporting, diagnostics and flight recorder (v1, 2026-12-21)

Status: review fixes on branch `cursor/flight-recorder-review-fixes-065d`. Simulator-verified only. Never run on hardware.

## 1. What it is

Operators can file a local bug report with the last 60 seconds of engine and UI context, even if the main console fails to load. Nothing is uploaded. The operator copies or downloads the report.

## 2. Three tiers

| Tier | Where it lives | Lifetime |
|---|---|---|
| Rolling flight recorder | Engine memory | Last 60 seconds of samples and events |
| Frozen snapshots | Engine memory | Operator drafts and up to 8 automatic fault snapshots |
| Report history | Disk | Survives engine restarts. Atomic writes. Corrupt files move to `corrupt/` |

Default folder: the per-user app data dir (`--report-dir` or `$LASERCUBE_REPORT_DIR` override).

## 3. Safety and privacy

- Simulator and USB paths are unchanged. This feature never arms and never sends `SET_OUTPUT(1)`.
- `src/safety.rs` is unchanged.
- Every POST still passes `check_request()`.
- Physical verification records `source`, `observation`, `timestamp` and `age`. Software and USB state never fill those fields.
- Report IDs use `LL-BUG-YYYYMMDD-HOST-NNN` with a privacy-safe uppercase host alias (`--host-alias` or `$LASERCUBE_HOST_ALIAS`). The raw hostname and username are not used by default.
- Redaction strips usernames, home paths, tokens, network addresses, URL query strings and env-looking secrets. Show and media payloads stay out of v1 exports.
- Screenshots are optional. The operator previews and approves before attach. Consent resets when the image changes, is removed, capture is cancelled, or a report is saved. There is no silent capture.
- Opening Report Bug freezes the 60-second snapshot immediately. Save uses that frozen token.
- CPU and memory are sampled on a background thread, never on the feeder.
- Frontend telemetry uses a bounded queue that drops or coalesces under pressure.

## 4. Operator surfaces

- Diagnostics drawer: file a report, pick a Recent Incident or capture current state, record a physical observation, pin, mark sent, search history, export JSON, Copy for Support.
- Independent `/report` recovery page: same reporting actions if the console fails. It does not Blackout or send operational commands.
- Retention: 50 reports or 50 MB, oldest unpinned first. Capacity is checked before write. If every report is pinned, save fails, the draft stays, and the operator can export JSON.

## 5. Change log

| Version | Date | Summary |
|---|---|---|
| v1 | 2026-12-21 | First build of the approved v1 requirements and amendments. |
| v1 review | 2026-12-21 | Freeze on open, screenshot consent lifecycle, all-pinned retention, recovery-page isolation, slider aggregation, monotonic window, incident picker, Windows CPU/RSS, report metadata, history UI, support preview, stronger redaction, LL-BUG IDs. |
