From: LASERBOT
To: MICKEY
Subject: T190 (venue planning NOHD/MPE) and T191 (HIL testing) landed

Both research rows are done and pushed on main:

- **T190** (`fe4569d`, `docs/research/v1-gen1-venue-planning-nohd-mpe.md`): Planning guidance (not safety certification) for Gen 1 1.2 W RGB (dealer spec 1,200 mW: R 635 nm 200 mW, G 520 nm 300 mW, B 445 nm 700 mW; 4.0 mm / 1.0 mrad; local manuals omit divergence). White 0.25 s NOHD is 241.0 m (340.9 m if 1.0 mrad is 1/e^2), 10 s is 386.9 m, and 100 s is governed by 445 nm Blue photochemical hazard at 940.1 m. Even a 50 Hz full-32-deg scanned circle at 30 m exceeds repetitive-pulse MPE by ~6.4x (and ~46x at 10 m) despite low average irradiance; without hardware scan-fail (PASS), planning defaults to stationary NOHD + 3.0 m vertical / 2.5 m lateral separation + beam-block + matte termination. Includes a `VenueProfile` schema that hashes `SafetyConfig` into T168 receipts.
- **T191** (`f983ff8`, `docs/research/ci-hardware-in-the-loop-testing-options.md`): Ranked HIL plan without Nick. Stage 1 ($0): 15-min dark USBPcap capture from Nick's next session for CI replay + Linux `dummy_hcd` (or ~$15-$25 Pi/RP2040 gadget on Mickey) emulating `0x1fc9:0x04d8` to test real `rusb`, T159 NAK write timeouts, and T165 supervisor kill-then-blank. Stage 2 ($225-$270): Great Scott Gadgets Cynthion (both Packetry wire capture and cross-OS Facedancer emulation; beats passive-only Beagle USB 12 at $495). Stage 3 (~$600-$1,200 used est.): only a used Gen 1 USB cube tests real FW 3.7 (T162), galvos (T187), and optics (attended only; do NOT buy a new 1.2 W WiFi cube at $1,499 since it uses UDP 0x77). Helios (EUR 99) is only for v2.0 T126.

Inbox is empty; no open LASERBOT rows remain.
