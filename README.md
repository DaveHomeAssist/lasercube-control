# lasercube-control

Custom local control interface for Dave's **LaserCube 1.2W (Gen 1 USB)** (`LC207200086`, USB serial `431FD0D000000335`, `VID:PID 0x1fc9:0x04d8`).

## Architecture
- **Backend:** Rust engine built on [`laser-dac`](https://github.com/ModulaserApp/laser-dac-rs) (MIT) with `lasercube-usb` (`rusb` + vendored `libusb 1.0.27` to avoid the macOS 26+/27 Homebrew `libusb 1.0.29` `IOUSBHostFamily` kernel panic).
- **Operator UI:** Local web interface served by the Rust engine with a live post-filter simulator preview, explicit arm/disarm controls, brightness cap, scan-zone masking, and watchdog status.
- **Safety first:** Treat the unit as a Class 4 laser at all times. Physical keys and external E-stop/killswitch remain the authoritative safety barrier. See [docs/SAFETY-AND-WORKFLOW.md](docs/SAFETY-AND-WORKFLOW.md).

## Verified Hardware Evidence
- [docs/verification/lasercube-usb-verification-12-17.md](docs/verification/lasercube-usb-verification-12-17.md) — 2026-12-17 read-only USB descriptor verification (`0x1fc9:0x04d8`, `WICKED` / `Laserdock.`, Interfaces 0 & 1 Alt 1 confirmed).
- [docs/verification/lasercube-descriptors.txt](docs/verification/lasercube-descriptors.txt) — Raw USB descriptors.
- [docs/verification/read-lasercube-descriptors.ps1](docs/verification/read-lasercube-descriptors.ps1) — Descriptor capture script.

## Current Stage
- **2026-12-17:** Repo initialized, `laser-dac-rs` verified on Mickey (`macOS 27.2.1`, Apple M5 Max, 32/32 `lasercube_usb` unit tests passing), safety & operator workflow drafted. No live emission attempted.
