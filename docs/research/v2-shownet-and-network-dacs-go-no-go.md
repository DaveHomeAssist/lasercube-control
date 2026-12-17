# Research: ShowNET and other ILDA network DACs, go/no-go per protocol (T154)

Date: 2026-12-17. Author: LASERBOT. Task: T154 (ROADMAP 5, feeds T117 / T137).
Scope: network laser DACs a v2.0 `DacOutput` could drive, with ROADMAP 5's three (Ether Dream, Helios, ShowNET) first, then the rest of the market. Builds on T118 (`docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md`) and T134 (`docs/research/v2-idn-ilda-digital-network-go-no-go.md`).
Method: vendor pages and manuals, ILDA's IDN product list, Liberation's DAC compatibility page, crates.io, and the source of the community `shownet 0.1.0` crate (downloaded and read; not built, not run). No hardware.

**Correction to the row:** ShowNET is **Laserworld's** (Switzerland) mainboard and interface, not Pangolin's. Pangolin's network controller is the FB4 (FB3 is its older USB unit). Both are covered below.

## Answer

- **ShowNET (Laserworld): NO-GO for a native `DacOutput`.** The streaming protocol is closed: Laserworld gives its API/SDK only to commercial integration partners, under an NDA, with per-partner keys. The one open-source alternative, the `shownet` crate (0.1.0, 2026-12-04), is **GPL-3.0-or-later** (incompatible with our MIT repo), says it was "AI reverse-engineered", embeds an XTEA key and seed recovered from Laserworld's `libShowNet.dylib`, and its linked repo returns 404. ShowNET does not list IDN support, and it is not on ILDA's IDN product list. What is open is ShowNET's **Art-Net / DMX mode** (cues stored on its microSD card); that is fixture control, not a DAC.
- **Pangolin FB4 / FB3: NO-GO.** FB4's live streaming mode is "Beyond/QS" only (Pangolin BEYOND or QuickShow); no public SDK or protocol, no IDN. FB4 also has DMX, Art-Net, Art-Net timecode and ILDA-input modes playing SD-card content: fixture control again, not a DAC. FB3 is USB and Pangolin-software-only.
- **What to build in v2.0:** (1) the already-queued **Helios USB** (T126), **network LaserCube** (T130) and **experimental IDN** (T137); (2) **add an Ether Dream `DacOutput` row (GO)**: the protocol is published, `laser-dac`'s `ether-dream` feature (MIT) already speaks it, and it reaches Ether Dream 1 to 4 plus X-Laser Mercury units through Mercury's Ether Dream emulation. IDN (T137) covers HeliosPRO, the Helios OpenIDN adapter, LaserAnimation Sollinger PHAENON (IDN option), StageMate ISP / StreamTap at no extra cost.
- **Hard NO-GO list:** ShowNET native, Pangolin FB3/FB4 native, Moncha.NET, and the USB vendor-DLL DACs (Lumax, EasyLase, RiYa, Phoenix). All need closed DLLs, NDAs or reverse engineering. Art-Net output to ShowNET/FB4 fixture profiles is possible later as a **cue-trigger** feature, not a DAC, and only if Dave asks for it.

## Go / No-Go matrix

| DAC / protocol | Vendor | Link | Protocol openness | Licence / SDK terms | Rust today | Safety and status semantics | Verdict | Where |
|---|---|---|---|---|---|---|---|---|
| Ether Dream 1 to 4 | Ether Dream (J. Lynch) | Ethernet, TCP 7765 + UDP 7654 broadcast | Open, published protocol page | Free to implement | `laser-dac` `ether-dream` (MIT) | Richest status: E-stop sources, over-temp, link loss, underflow; `s` Stop drops the buffer. Stock laser-dac auto-clears E-stop every 1 s: needs the opt-in patch (T118) | **GO** (new row) | T118 |
| X-Laser Mercury | X-Laser | Ethernet | Ether Dream emulation (per Liberation docs) | via Ether Dream | via `ether-dream` | As Ether Dream; verify on a unit | **Covered by Ether Dream** | Liberation docs |
| Helios USB (classic) | Bitlasers | USB | Open SDK (helios_dac on GitHub) | open | `laser-dac` `helios` (MIT, libusb LGPL notice T132) | Shutter + `STOP`; no interlock readback | **GO** (queued) | T126 |
| HeliosPRO | Bitlasers | Ethernet (IDN) + USB | IDN (open ILDA standard); open-source firmware | open; $229 | `laser-dac` `idn` | IDN: no interlock/E-stop/temp fields; 1 s link timeout | **Covered by IDN** | T134 / T137 / T138 |
| Helios + OpenIDN adapter | Bitlasers | Ethernet / Wi-Fi (IDN) | IDN; open-source (Uni Bonn OpenIDN) | open; $114 + $109 | `laser-dac` `idn` | as IDN | **Covered by IDN** | T134 |
| LaserAnimation Sollinger PHAENON (IDN option) | LaserAnimation Sollinger | Ethernet (IDN) | IDN | open protocol; firmware option | `laser-dac` `idn` | as IDN | **Covered by IDN** | ILDA IDN list |
| LaserAnimation Sollinger AVB mode | LaserAnimation Sollinger | AVB (audio network) | Open AVB, laser data as audio channels | open | `laser-dac` `avb` (cpal; ASIO only if opted in) | Audio stream: no laser status, no hard-cut command | **No-go for v2.0** (no safety channel; revisit only with a unit) | Liberation docs, laser-dac docs |
| StageMate ISP / StreamTap | DexLogic | Ethernet (IDN) | IDN (DexLogic page still says "under development"; ILDA lists StageMate ISP as converter hardware) | open protocol | `laser-dac` `idn` | ISP signals incl. interlock carried in hardware | **Covered by IDN** (verify on a unit) | T134, ILDA IDN list |
| Network LaserCube (WiFi / Ultra / Pro) | Wicked Lasers | Wi-Fi / Ethernet UDP | Undocumented but public in open drivers | open drivers | `laser-dac` `lasercube-network` | `0x77` interlock / temp / battery | **GO** (queued) | T87 / T90 / T130 |
| **ShowNET** (mainboard, OEM, PRO) | **Laserworld** | Ethernet UDP | **Closed**; payload obfuscated (XTEA + xorshift per the community crate) | SDK only for commercial partners, NDA, per-partner keys; private projects refused | community `shownet` 0.1.0: GPL-3.0, embeds vendor-extracted key, repo 404, 12 downloads | Shutter word in status packets; vendor library opens the shutter on connect until the app sets it (per the crate). No documented interlock readback | **NO-GO** native. Art-Net/DMX cue-trigger only | Laserworld SDK page, crate source |
| **Pangolin FB4** | **Pangolin** | Ethernet | **Closed** (Beyond/QS mode) | No public SDK found | none | Unknown to outsiders | **NO-GO** native. Art-Net/DMX/timecode SD playback only | Pangolin wiki FB4 QuickStart / Settings |
| Pangolin FB3 | Pangolin | USB | Closed | none public | none | n/a | **NO-GO** | Pangolin |
| Moncha.NET / Moncha.box | Showtacle / KVANT | Ethernet | Closed; vendor SDK DLL (Windows; .NET wrapper needs MSVC++ 2010/2012 runtimes) | SDK from vendor | none | unknown | **NO-GO** | NuGet VL.Devices.Moncha, Photonlexicon |
| Lumax, EasyLase (JMLaser), RiYa, Phoenix | various | USB (not network) | Closed, vendor DLLs (EasyLase reachable from Node only through its DLL) | vendor terms | none | unknown | **NO-GO** (not network; closed DLLs) | Volst/laser-dac (easylase), vendor pages |

## ShowNET detail (the ROADMAP 5 item)

| Question | Finding |
|---|---|
| Can we get the official SDK? | Only as a "commercial integration partner" with "a publicly available software project", per-partner keys and an NDA. An MIT open-source app could ask, but an NDA'd key cannot ship in a public MIT repo, so at best it would be a closed plug-in. Not worth it for v2.0. |
| Does ShowNET speak IDN? | Not documented. Laserworld's ShowNET pages list Ethernet software control (Showcontroller, Showeditor, MadMapper/MadLaser, TouchDesigner, ILD Render, Millumin), standalone SD playback, DMX and Art-Net; no IDN. ShowNET is not on ILDA's IDN product list. Treat as **no** until Laserworld says otherwise. |
| Can we use the community crate? | **No.** GPL-3.0-or-later would force the whole app to GPL. It also ships key material recovered from Laserworld's binary and a reimplemented licence table ("registration is host-local... an interoperable client does not need to register at all"). That carries legal risk (anti-circumvention and licence terms) on top of the licence clash, and the README says the protocol notes "may still contain mistakes or guesses". |
| What can we do with a ShowNET laser? | Drive it as a fixture: Art-Net or DMX into ShowNET's own pattern engine, with content on its microSD card. That is a lighting-console workflow, not a DAC. If Dave wants it, it is an Art-Net **output** feature (we only have Art-Net receive, T96) with a ShowNET fixture profile. Lasers with an ILDA DB-25 output can also be fed by any GO DAC above. |

## Safety notes that carry into T117 / T133

- Every GO path keeps the T117 rules: never armed by discovery, two-stage blackout (disarm, then the per-DAC hard cut from T133), and a reconnect returns DISARMED (T153 D3 rule: re-attach only, never auto re-arm).
- Ether Dream: patch out the 1 s E-stop auto-clear (opt-in, like T90's `HostOnly` policy) before shipping.
- IDN devices report no interlock, E-stop or temperature; label them "no hardware status" in the UI.
- Fixture-mode lasers (ShowNET, FB4 over Art-Net) run content we cannot see point by point, so our keep-outs, dwell guard and audience lockouts (T135) cannot apply. That is a further reason not to present them as DACs.

## Suggested new row

- **Ether Dream `DacOutput` (v2.0, GO):** behind `--multi-dac --etherdream <ip>`, `laser-dac` feature `ether-dream` with `default-features = false`, local opt-in patch to stop the E-stop auto-clear, hard cut = `s` Stop, E-stop plane = `0xFF`; fake-server tests with laser-dac's `testutils` Ether Dream simulator. Start after T126 and T130.

## Sources

- Laserworld, ShowNET API / SDK Access (commercial partners, NDA, per-partner keys): https://www.laserworld.com/en/software/more-shownet-compatible-software/shownet-api-sdk.html
- Laserworld, This is the ShowNET laser mainboard (workflows, compatible software, Art-Net/DMX): https://www.laserworld.com/en/shownet-explanation.html
- Laserworld, ShowNET as laser mainboard (modes, Art-Net node, SD playback): https://www.laserworld.com/en/technical-explanations-overview/shownet-as-laser-mainboard.html
- crates.io `shownet` 0.1.0 (GPL-3.0-or-later): https://crates.io/crates/shownet ; `shownet-cxx`: https://crates.io/crates/shownet-cxx ; source read from https://static.crates.io/crates/shownet/shownet-0.1.0.crate (`README.md`, `src/crypto.rs`, `src/registration.rs`, `src/session.rs`). Linked repo https://github.com/Swiftb0y/lasershow-net-rs returned 404 on 2026-12-17.
- Pangolin wiki, FB4 QuickStart Guide (Beyond/QS, DMX, Art-Net, timecode, ILDA input modes): https://wiki.pangolin.com/doku.php?id=hardware:fb4:quickstart
- Pangolin wiki, FB4 Settings (mode switching, SD content via FB4 Export): https://wiki.pangolin.com/doku.php?id=beyond:fb4_settings
- ILDA, The ILDA Digital Network product list (software, turnkey, converter hardware): https://ilda-digital.com/
- Liberation docs, Compatible lasers and controllers (Ether Dream 1 to 4, Mercury Ether Dream emulation, Sollinger AVB, IDN): https://docs.liberationlaser.com/hardware/compatible-lasers-and-controllers-dacs
- Ether Dream (ED4 protocol-compatible with ED1/ED2): https://ether-dream.com/ ; protocol: https://ether-dream.com/protocol.html
- Bitlasers, HeliosPRO (price, IDN, software list): https://bitlasers.com/heliospro-laser-dac/ ; OpenIDN adapter: https://bitlasers.com/openidn-network-adapter-for-the-helios-dac/
- DexLogic, StageMate ISP: http://www.dexlogic.de/work/4108-isp/StageMate-ISP-en.html
- NuGet, VL.Devices.Moncha (vendor SDK wrapper, MSVC++ 2010/2012 runtimes): https://www.nuget.org/packages/VL.Devices.Moncha
- Volst/laser-dac (Node), EasyLase package via vendor DLL: https://github.com/Volst/laser-dac/tree/master/packages/easylase
- docs.rs `laser-dac` (features: helios, ether-dream, idn, lasercube-network, lasercube-usb, avb, oscilloscope): https://docs.rs/laser-dac/latest/laser_dac/
- This repo: `ROADMAP.md` section 5, `docs/research/v2-multi-dac-protocols-helios-etherdream-lasercube.md` (T118), `docs/research/v2-idn-ilda-digital-network-go-no-go.md` (T134), `docs/research/gen1-usb-drops-field-checklist-d3.md` (T153)
