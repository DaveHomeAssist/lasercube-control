# Research: v1.0 distribution with no paid signing (T86)

Date: 2026-12-17. Author: LASERBOT. Task: T86 (v1.0 release packaging; spending money is Dave's call).
Artifacts in scope: what `.github/workflows/release.yml` publishes today on every `v*` tag: `lasercube-control-macos-arm64.tar.gz` (bare CLI/server binary + walkthrough) and `lasercube-control-windows-x64.zip` (bare `.exe`), plus `SHA256SUMS.txt`. Nothing is signed by a paid identity today; README already says "Unsigned".
Method: Apple and Microsoft documentation and pricing pages, checked 2026-12-17. Prices are list prices in USD before tax.

## Recommendation (Dave decides)

**For v1.0: spend $0.** Keep shipping the ad-hoc-signed macOS binary and the unsigned Windows exe, and fix the friction with documentation and an install path that never picks up the quarantine / Mark-of-the-Web flag:

1. macOS: keep the ad-hoc signature (the arm64 linker already adds one; add an explicit `codesign --force --sign - ` plus `codesign --verify` step after any strip so it can't silently break). Tell users to install with a terminal one-liner (`gh release download` or `curl -LO`, then `shasum -a 256 -c`), which does not set `com.apple.quarantine`, so Gatekeeper never prompts. For browser downloads, document `xattr -dr com.apple.quarantine <folder>` or System Settings > Privacy & Security > Open Anyway.
2. Windows: document the SmartScreen "More info" > "Run anyway" step with a screenshot, plus the no-prompt path: download with `curl.exe` / `gh release download` / `Invoke-WebRequest` or run `Unblock-File` on the zip before extracting. Nick's PC already gets builds this way, not through a browser.
3. Users of v1.0 are a handful of known people (Dave, Nick, a few operators), so a one-time "Open Anyway" or "Run anyway" is acceptable. A signing purchase buys polish for strangers, not safety for this group.

**When to pay:** the first time v1.x goes to people who download from a browser and won't follow instructions (public launch, AV by Dave customers). Then, in this order:

- **Apple Developer Program, 99 USD/year (individual):** the only way to remove the macOS warning. Developer ID Application cert + hardened runtime + `notarytool` in CI. Highest value per dollar because macOS has no "reputation" path.
- **Azure Artifact Signing (formerly Trusted Signing) Basic, 9.99 USD/month (about 120 USD/year):** Dave is US-based, so he is eligible as an individual developer. It shows a verified publisher name and passes Smart App Control, but SmartScreen can still warn until downloads build reputation. Do not buy an EV certificate: Microsoft says EV no longer bypasses SmartScreen.
- **Free alternative for Windows: SignPath Foundation.** The repo is public and MIT, so it may qualify, but only after a release exists, the publisher shown is "SignPath Foundation" rather than Dave, and every component must be open source. Worth one application before paying Azure.

## Options

| Option | Cost | macOS first-run | Windows first-run | Work | Verdict |
|---|---|---|---|---|---|
| A. Ad-hoc mac + unsigned exe, docs + CLI install path | 0 | none via curl/gh; browser: blocked, then Open Anyway (admin password) once | none via curl/gh/Unblock-File; browser: "Windows protected your PC" > More info > Run anyway; **blocked outright** if Smart App Control is in enforcement | release notes + README section + one CI `codesign` step | **Recommended for v1.0** |
| B. A + Apple Developer ID + notarization | 99 USD/yr | normal "downloaded from the internet" confirm, no block | as A | Apple enrollment, cert in CI secrets, hardened runtime, `notarytool submit --wait` | First paid step, at public launch |
| C. A + Azure Artifact Signing Basic | 9.99 USD/mo | as A | signed, publisher name shown; SmartScreen may still warn on new builds until reputation builds; Smart App Control allows it | Azure subscription, identity validation in the portal, signing action in CI | Second paid step |
| D. A + SignPath Foundation (OSS) | 0 | as A | as C, publisher "SignPath Foundation" | application, their build/approval rules, must be released first | Try before C |
| E. B + C | about 219 USD/yr | clean | clean once reputation builds | both | Public product |
| F. OV/EV certificate from a CA | OV from about 129 USD/yr, EV about 349 USD/yr, plus a hardware token or cloud HSM | as A | same SmartScreen behaviour as C (EV no longer helps) | token handling in CI is awkward | Not recommended |
| G. Microsoft Store (MSIX) | free signing (Store account needed) | n/a | no SmartScreen | MSIX packaging; poor fit for a USB tool needing a libusbK/WinUSB driver | Not for v1.0 |

## macOS details

| Topic | What happens | Source |
|---|---|---|
| Ad-hoc signature | On Apple silicon every native arm64 executable must carry a signature to run; ad-hoc (`codesign -s -`) is enough, and Apple's `ld` adds one automatically, so `cargo build` output already runs locally. Ad-hoc proves nothing about the publisher, so Gatekeeper treats it like unsigned for downloaded files. Re-sign after `strip` or any edit | Eclectic Light (Apple silicon requires signed code); Apple notarization doc (ad hoc not accepted for notarization) |
| Quarantine trigger | Browsers, Mail, AirDrop set `com.apple.quarantine` on the download; Archive Utility copies it onto extracted files. Gatekeeper only assesses quarantined files. `curl`, `gh release download`, `git clone`, `cargo install` (builds locally) do not set it | Apple Support 102445; standard macOS behaviour |
| macOS 15 Sequoia and later | "users will no longer be able to Control-click to override Gatekeeper when opening software that isn't signed correctly or notarized". The path is: try to open, dismiss the dialog, System Settings > Privacy & Security > Open Anyway, confirm, admin password. Needed once per binary version | Apple Developer news "Updates to runtime protection in macOS Sequoia"; Apple Support 102445 |
| CLI escape hatch | `xattr -dr com.apple.quarantine ~/Downloads/lasercube-control-macos-arm64` before first run. Safe here because `SHA256SUMS.txt` lets the user verify the archive first | standard macOS tooling |
| Notarization | Requires Developer Program membership (99 USD/yr, individual enrollment allowed), a **Developer ID Application** certificate (not ad hoc), **Hardened Runtime** enabled, submission with `notarytool` (altool retired 2023-11-01), then `stapler staple`. A bare CLI binary or tar.gz cannot be stapled; ship it in a zip (ticket found online) or a signed `.pkg` / `.dmg` (stapleable). The vendored libusb is statically linked, so no extra dylibs to sign | Apple: Notarizing macOS software before distribution; Apple Developer Program pricing |

## Windows details

| Topic | What happens | Source |
|---|---|---|
| Unsigned exe from a browser | Downloaded zip carries Mark of the Web; Explorer's extract copies it to the exe. First run: blue "Windows protected your PC / Microsoft Defender SmartScreen prevented an unrecognized app from starting". Only "Don't run" is shown until the user clicks **More info**, which reveals "Publisher: Unknown publisher" and **Run anyway**. Enterprise policy can remove the option | Microsoft Learn, SmartScreen reputation for Windows app developers |
| Reputation | Two signals: publisher (signed, known cert) and file hash. Unsigned files start at zero reputation for **every new version**; reputation carries across versions only with the same signing identity | same |
| EV | "EV certificates no longer bypass SmartScreen ... Paying a premium for EV solely to avoid SmartScreen warnings is no longer justified" | same |
| Smart App Control (Windows 11) | In enforcement mode, "unknown, unsigned code" is blocked with no Run anyway, unless signed by a Trusted Root Program CA. On by default only on some clean installs, starts in evaluation mode. Check Nick's PC: Windows Security > App & browser control | Microsoft Learn, Smart App Control overview |
| Avoid the prompt | `curl.exe -LO` / `gh release download` / PowerShell download without MOTW, or `Unblock-File .\lasercube-control-windows-x64.zip` before extracting | standard Windows behaviour |
| Azure Artifact Signing | Basic 9.99 USD/month, 5,000 signatures; Premium 99.99 USD/month, 100,000; overage 0.005 USD/signature (Azure retail prices API, 2026-12-17). Public Trust for individuals: US or Canada only; organizations in a longer country list. Identity validation only in the Azure portal | Azure retail prices API; Microsoft Learn, Artifact Signing quickstart |
| Separate from signing | The Gen 1 still needs the libusbK/WinUSB driver (Zadig) on Windows; that friction is unchanged by any option above | `docs/GATE-2-CHECKLIST.md` |

## Suggested release-notes text (option A)

> **macOS (Apple silicon):** this build is not notarized. Easiest: `gh release download vX.Y.Z -R DaveHomeAssist/lasercube-control -p '*macos*' -p SHA256SUMS.txt && shasum -a 256 -c --ignore-missing SHA256SUMS.txt`. If you downloaded it in a browser and macOS says it can't verify the app, run `xattr -dr com.apple.quarantine <extracted folder>`, or open System Settings > Privacy & Security and click Open Anyway.
> **Windows:** this exe is not code-signed. If you see "Windows protected your PC", click More info, then Run anyway. To skip the prompt, run `Unblock-File` on the zip before extracting.

## Not answered here

- Whether Nick's PC has Smart App Control in enforcement (one look in Windows Security settles it).
- SignPath Foundation turnaround time and whether they accept a project with one maintainer.

## Sources

- Apple Developer Program, pricing (99 USD per membership year): https://developer.apple.com/programs/whats-included/
- Apple, Notarizing macOS software before distribution: https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution
- Apple Developer news, Updates to runtime protection in macOS Sequoia: https://developer.apple.com/news/?id=saqachfa
- Apple Support, Safely open apps on your Mac (102445): https://support.apple.com/102445
- Eclectic Light, Apple Silicon Macs will require signed code (2020-08-22): https://eclecticlight.co/2020/08/22/apple-silicon-macs-will-require-signed-code/
- Microsoft Learn, SmartScreen reputation for Windows app developers: https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation
- Microsoft Learn, Smart App Control overview: https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview
- Microsoft Learn, Artifact Signing quickstart (eligibility): https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart
- Azure retail prices API (Trusted Signing meters): https://prices.azure.com/api/retail/prices
- ZeroRaised, How to code sign a Windows app as an indie developer (2026, OV/EV CA prices checked 2026-11-23): https://zeroraised.com/blog/how-to-code-sign-a-windows-app-as-an-indie-developer
- SignPath Foundation terms: https://signpath.org/terms
- Repo: `.github/workflows/release.yml`, `README.md` (Prebuilt binaries), `Cargo.toml` (MIT, vendored libusb)
