# Bug reporting, diagnostics and flight recorder (v1, 2026-12-21)

Status: built on branch `cursor/bug-reporting-flight-recorder-c5d1` for review. Simulator-verified only. Never run on hardware.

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
- Report IDs use a privacy-safe host alias (`--host-alias` or `$LASERCUBE_HOST_ALIAS`). The raw hostname and username are not used by default.
- Redaction strips usernames, home paths, tokens and env-looking secrets. Show and media payloads stay out unless the operator ticks Include.
- Screenshots are optional. The operator previews and approves before attach. There is no silent capture.
- CPU and memory are sampled on a background thread, never on the feeder.
- Frontend telemetry uses a bounded queue that drops or coalesces under pressure.

## 4. Operator surfaces

- Diagnostics drawer: file a report, record a physical observation, pin, mark sent, Copy for Support.
- Independent `/report` recovery page: same actions if the console fails.
- Retention: 50 reports or 50 MB, oldest unpinned first. Pinned reports stay.

## 5. Change log

| Version | Date | Summary |
|---|---|---|
| v1 | 2026-12-21 | First build of the approved v1 requirements and amendments. |
