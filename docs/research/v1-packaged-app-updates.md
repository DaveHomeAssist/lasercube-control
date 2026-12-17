# Research: updates for the packaged app (T185)

Date: 2026-12-17. Author: LASERBOT. Task: T185 (v1.0 packaging: updates, signature checks without paid signing, armed lockout, rollback).
Builds on `docs/research/v1-distribution-without-paid-signing.md` (T86). Code and workflows read: `.github/workflows/release.yml`, `Cargo.toml`, `src/supervisor.rs` (T165), `src/showfile.rs` (`.lcc` format `lasercube-show` v1), `src/walkthrough/receipt.rs` / `runner.rs` (receipts in the walkthrough evidence folder).
Crate versions and licences were read from the crates.io API on 2026-12-17. Nothing was installed, signed or released for this note.

## Recommendation

1. **v1.0: manual download plus a passive "update available" check (recommended).** Keep T86's manual release flow (`lasercube-control-macos-arm64.tar.gz`, `.dmg`, `lasercube-control-windows-x64.zip`, `SHA256SUMS.txt`). Add (a) a **minisign signature** over `SHA256SUMS.txt` on each release, verified with the public key embedded in the binary, and (b) an opt-in, once-per-launch version check (off unless `--update-check`, or a UI toggle) that only shows a badge and a link. It never downloads, swaps or restarts anything. Effort: ~0.5 to 1 agent-day.
2. **v1.5: an operator-run `lasercube-control update` command plus `rollback`.** The command downloads the new release into a side-by-side versioned folder, verifies the minisign signature and SHA-256, and only then switches the "current" pointer. It refuses unless the app is `DISARMED`, the USB device is closed, no walkthrough or show is running, and no `serve` process from that install is alive. Effort: ~1.5 to 2.5 agent-days. Use `self-replace` (`1.5.1`, Apache-2.0) only for the Windows in-use `.exe` case, or avoid it entirely with versioned folders and a launcher.
3. **Not recommended:** `cargo-dist` / `axoupdater` (would replace our working `release.yml`, and its updater is not a signature check), `self_update` as the main path (pulls an HTTP stack and archive code into the binary; its signature option is a separate zip-comment scheme, not minisign), and Sparkle / WinSparkle (native GUI frameworks that expect a GUI app bundle / Windows GUI app and add C/ObjC FFI; our shipped artifact is a CLI/server binary plus a launcher and a browser UI).

## 1. What we ship today (Verified)

| Item | State | Source |
| --- | --- | --- |
| Release artifacts | macOS arm64 `.tar.gz` + `.dmg` (`.app` with `launch` script), Windows x64 `.zip` + `.cmd` launcher, `SHA256SUMS.txt` | `.github/workflows/release.yml` |
| Code signing | None paid; macOS `.app` is ad-hoc signed and verified in CI; README says "Unsigned" | T86 note, `release.yml` |
| Version | `Cargo.toml` `version = "0.1.0"`; release version comes from the `v*` tag | `Cargo.toml`, `release.yml` |
| Settings / show data | Safety config, keep-out masks, calibration live inside versioned `.lcc` show files (`format: "lasercube-show"`, `version: 1`); loading a show blacks out and stays DISARMED | `src/showfile.rs` |
| Receipts | Walkthrough `receipt.json` / `receipt.md` written into the run's evidence folder | `src/walkthrough/receipt.rs:230-235`, `runner.rs:151` |
| Supervisor (T165) | On a child fault it kills, blacks out, verifies, and **never restarts** the server; exit code `EXIT_PRESS_ESTOP` if it cannot verify dark | `src/supervisor.rs:24, 662, 841` |

## 2. Update mechanisms compared

| Option | Versions / licence (Verified, crates.io 2026-12-17) | Fit for us | Main drawbacks |
| --- | --- | --- | --- |
| Manual GitHub Release download + passive check | No new crate needed (`ureq`/`reqwest` only if a check is added) | Best for v1.0: matches T86's CLI-download path, which avoids quarantine / Mark-of-the-Web prompts | Operator must act; badge needs network |
| `cargo-dist` (`dist`) + `axoupdater` | `cargo-dist 0.34.0`, `axoupdater 0.10.3`, both MIT OR Apache-2.0 | Low: replaces our `release.yml` packaging | Updater trusts the release host + checksums; no minisign-style independent signature found in our check; unsigned binaries still hit Gatekeeper / SmartScreen |
| `self_update` | `1.4.0`, MIT; uses `self-replace 1.x` for the in-use binary; optional `signatures` feature via `zipsign-api 0.3` | Medium for v1.5 as a helper only | Heavy dependency tree (reqwest/ureq, zip, tar, etc.); signature scheme is zipsign, not minisign; does its own download + replace, which would need wrapping in our lockout |
| Sparkle (macOS) / WinSparkle (Windows) | Native libraries; Sparkle LICENSE and WinSparkle `COPYING` are MIT-style permissive (read 2026-12-17) | Poor | Built for GUI `.app` bundles / Windows GUI apps; C/Objective-C FFI; Sparkle expects appcast + EdDSA keys; our UI is a browser talking to a local server |

## 3. Signature checks without paid OS signing

| Check | What it protects | What it does NOT do |
| --- | --- | --- |
| `SHA256SUMS.txt` alone | Accidental corruption in transit or on disk | Nothing against a compromised release or account: an attacker who replaces the archive can replace the sums too |
| **minisign** (`minisign-verify 0.3.2`, MIT, **zero normal dependencies**, pure Rust) | Tampered or swapped release artifacts and a compromised CDN/mirror, as long as the offline Ed25519 secret key stays safe. Public key is embedded in the binary; verification is offline | Does not change macOS Gatekeeper or Windows SmartScreen (those check OS code-signing identities, not minisign); does not protect against a stolen secret key or a compromised source tree before signing |
| `cosign` / Sigstore | Keyless signing tied to CI identity, transparency log | Needs network for full verification, a larger toolchain, and is aimed at supply-chain attestation; overkill for a handful of known users |

Proposed release step: `minisign -Sm SHA256SUMS.txt` on a machine Dave controls (not in CI, so the secret key never sits in GitHub), upload `SHA256SUMS.txt.minisig`, and publish the public key in README and inside the binary. Key rotation needs a new release signed by the old key (or a documented manual reinstall).

## 4. Class 4 safety lockout rules (must hold for any updater)

1. **Never automatic.** No auto-download, no auto-swap, no auto-restart, ever. Checks only report.
2. **Refuse unless all are true:** output state `DISARMED`, USB device closed (simulator mode counts as closed), no active walkthrough, no running show/clip playback, and no `serve` (or `serve --supervised`) process running from the install being updated. Otherwise print the reason and exit non-zero without changing files.
3. **Never update from inside the running server or web UI.** The UI may show "update available" and instructions only.
4. **Do not fight the T165 supervisor:** an update must not stop a supervised server. Because the supervisor treats a child exit/kill as a fault and never restarts it, updating while supervised is running could trigger a blackout and the E-stop alarm. Rule 2 (no `serve` process alive) prevents this; document "stop the server, then update".
5. **Start DISARMED after any update or rollback**, as the server already does on startup.
6. **Log every update/rollback** (old version, new version, signature result, time) next to the install for later receipts.

## 5. Rollback and data compatibility

- **Layout:** versioned folders (`versions/<version>/`) with a small launcher or `current` pointer; keep at least the previous version (`lasercube-control.prev` or the prior folder). A `lasercube-control rollback` command switches back under the same lockout rules.
- **Before a gig:** keep the last known-good version installed locally; never update on show day.
- **Data:** keep `.lcc` show files, calibration and walkthrough receipts **outside** the version folders, so swapping binaries never touches them. `.lcc` is versioned (`version: 1`); a newer file version must be refused cleanly by an older binary rather than misread, and new versions should keep reading older files (additive fields with defaults, as T131 effects already do). Back up `.lcc` files before the first launch of a new version.

## Open calls for Dave

1. v1.0 scope: manual download + minisign-signed `SHA256SUMS.txt` + passive badge only (recommended)?
2. Where the minisign secret key lives (offline, Dave-controlled machine; recommended) and who may sign releases.
3. Whether the passive check is off by default (recommended, keeps the app offline-by-default) or on.
4. v1.5: `update`/`rollback` commands with versioned folders (recommended) vs in-place replace with `self-replace`.

## Sources

- `docs/research/v1-distribution-without-paid-signing.md` (T86), `.github/workflows/release.yml`, `Cargo.toml`, `src/supervisor.rs`, `src/showfile.rs`, `src/walkthrough/receipt.rs`.
- crates.io API: https://crates.io/api/v1/crates/minisign-verify , https://crates.io/api/v1/crates/self_update , https://crates.io/api/v1/crates/axoupdater , https://crates.io/api/v1/crates/cargo-dist , https://crates.io/api/v1/crates/self-replace
- minisign-verify: https://github.com/jedisct1/rust-minisign-verify
- self_update: https://github.com/jaemk/self_update (Cargo.toml features `signatures` -> `zipsign-api`, `checksums`)
- axoupdater: https://github.com/axodotdev/axoupdater ; cargo-dist: https://github.com/axodotdev/cargo-dist
- self-replace: https://github.com/mitsuhiko/self-replace
- Sparkle LICENSE: https://github.com/sparkle-project/Sparkle/blob/2.x/LICENSE ; WinSparkle COPYING: https://github.com/vslavik/winsparkle/blob/master/COPYING
