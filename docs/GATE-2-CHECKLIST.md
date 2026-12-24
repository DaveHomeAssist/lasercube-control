# Gate 2 Hardware Verification Checklist & Live-Mode Access Proposal

Last updated: 2026-12-17
Target unit: Wicked Lasers / X-Laser LaserCube 1.2W Gen 1 USB (`S/N: LC207200086`, FW `3.7`, `0x1FC9:0x04D8`)
Host with attached hardware: `DESKTOP-OAURU90` (Windows, libusbK, Nick's house)

> **Class 4 Laser Notice:** Software controls (`VerifiedLaserCubeBackend`, `SafetyFilter`, UI watchdog, `Space`/`Esc` blackout) are defense-in-depth only. Physical keys, interlock, E-stop, OD4+ eyewear, and room controls remain mandatory for every test.

---

## Checklist A — Keys OFF / E-Stop Engaged Dry Run (`serve --allow-usb`)

**Preconditions (must be confirmed by operator at the unit before running):**
- Both physical key switches are **OFF**.
- External **E-stop is engaged** (pushed in).
- Main power switch is ON; USB connected to `DESKTOP-OAURU90`.
- Repo pulled to the commit containing `VerifiedLaserCubeBackend` (`SET_OUTPUT(0)` + `CMD_GET_OUTPUT` `0x81` read-back) and `cargo test` passes with zero warnings.
- Operator explicitly authorizes running `--allow-usb` (first run that intentionally sends output control commands).

**Steps & Pass Criteria:**
1. **Read-only sanity check (optional re-verify):** Run `lasercube-control probe-info` and confirm FW `3.7`, `64000` max PPS, `768` ring buffer, `output_enabled = 1` (boot quirk).
2. **Launch in USB mode (boots DISARMED):** Run `lasercube-control serve --allow-usb` on a non-forwarded localhost port (see Proposal below).
3. **Connect & verify `0x81 == 0`:**
   - Click **Connect USB** (or verify startup connect).
   - Confirm UI shows connected, state is **DISARMED**, hardware max PPS reads `64000`, and logs confirm `GET_OUTPUT 0x81 verified 0` with no read-back error.
4. **Two-step arm → Test Grid → Disarm (`0x81 == 0`):**
   - Complete the two-step unlock (`ARM` -> `LASER ON`) while brightness cap is `<= 10%` and pattern is `Test Grid`.
   - Confirm UI transitions to live output without errors.
   - Click **DISARM**. It has no key: `Space`/`Esc` are **BLACKOUT**, which stays ARMED.
   - Confirm state returns immediately to **DISARMED** and no `0x81` read-back mismatch error occurs.
5. **USB unplug auto-disarm:**
   - Re-arm to `Test Grid`.
   - Physically unplug the Micro-USB cable from the LaserCube.
   - Confirm the engine immediately auto-disarms (`DISARMED`), marks USB disconnected, and surfaces the disconnect event in the UI.
   - Plug the USB cable back in and confirm it **does not** auto-rearm (remains `DISARMED`).
6. **Browser-close watchdog disarm:**
   - Reconnect USB and arm to `Test Grid`.
   - Close the browser tab cleanly (or kill the browser window).
   - Confirm within `~1.5 s` (`WATCHDOG_TIMEOUT = 1500 ms`) the server logs `UI heartbeat watchdog expired` and forces `DISARMED` + `SET_OUTPUT(0)` (`0x81 == 0`).

---

## Checklist B — First Light (Live Emission)

**Preconditions (do not start until Checklist A passes 100%):**
- **Operator physically at the unit:** Nick stays at the LaserCube with a hand on the E-stop for the entire live session. Never fire live emission remotely from Mickey alone.
- **Room & beam path:**
  - Aimed at a matte, non-reflective wall or screen, or above head height. Never sweep the room at eye level.
  - All mirrors, glass, and reflective surfaces cleared out of the beam path.
  - App scan zone and horizon floor configured in simulator first to match the room.
- **Eyewear:** Everyone near the beam wears laser safety glasses rated for the unit's red (635 nm), green (520 nm), and blue (445 nm) wavelengths printed on the unit label (OD4+).
- **Defaults verified:** Brightness cap `<= 10%`, PPS `<= 25 kpps`, moving pattern only (dwell guard blanks any stationary beam).

**Steps & Pass Criteria:**
1. Turn physical keys **ON** (after any power-up, cycle the key OFF then ON) and pull the **E-stop** OUT while software is still **DISARMED**. Wait for the E-stop box's white light to flash twice, then press the **GREEN** button **once** (do not hold it or press it rapidly; press once more after ~10 s if nothing changes). US units latch dark until GREEN is pressed: this missing step caused every dark run on 2026-12-17. Confirm **zero light** is emitted (validating `SET_OUTPUT(0)` + `0x81 == 0` held emission off).
2. Two-step arm (`ARM` -> `LASER ON`) at **`<= 10%` brightness** with a moving test pattern (`Test Grid` or `Circle`).
3. **Verify every kill path blanks light immediately:**
   - Press physical **E-stop** -> light cuts instantly. Disarm in UI, release E-stop, confirm light stays off. The E-stop re-latches the cube: repeat the key cycle, E-stop OUT and GREEN from step 1 before re-arming.
   - Re-arm -> press `Space`/`Esc` (**BLACKOUT**) -> light blanks instantly and the state stays **ARMED**. Then click **DISARM**.
   - Re-arm -> unplug Micro-USB -> light blanks instantly and stays disarmed on replug.
   - Re-arm -> close browser tab -> watchdog blanks light within `~1.5 s`.
4. **Verify safety masking:** Confirm the configured scan zone bounds and horizon floor clip/blank the beam where expected on the wall.
5. **Brightness ramp:** Only after steps 1–4 pass, raise brightness in small steps while verifying thermal/optical safety.
6. **Public/show compliance:** Before any public or audience-facing show in the US, check FDA laser light show variance requirements and venue Laser Safety Officer (LSO) rules.

---

## Open Question — Restricting Remote Access for Live Mode (`--allow-usb`)

### Problem
- `DESKTOP-OAURU90` sits on the `nononsensephl` tailnet (`100.123.118.113`), which also includes another user's machine (`ILLIXIR`). Mickey is `100.100.121.19` on `nononsensephl` (separate from Mickey's primary tailnet `100.122.137.74`).
- `c09760c` added `Host`/`Origin`/`Content-Type` CSRF checks requiring `127.0.0.1:<port>` or `localhost:<port>`. This protects against browser CSRF, **not** against a non-browser tailnet client (`curl` can trivially set `Host: 127.0.0.1:8765` and `Origin: http://127.0.0.1:8765`) whenever a port-forward exposes the port.
- It also breaks the existing Windows port-forward (`100.123.118.113:8765 -> 127.0.0.1:8765`) used for remote simulator viewing.

### Options Considered
1. **Option A (Recommended): Network-level isolation — Live mode on a non-forwarded localhost port + RustDesk-only**
   - Keep `serve --allow-usb` bound strictly to `127.0.0.1` on a dedicated non-forwarded port (e.g., `--port 8766`), with **no** Windows port-forward pointing at it.
   - Drive live sessions only locally on `DESKTOP-OAURU90` (or via RustDesk with Nick at the E-stop).
   - Keep Windows logon autostart strictly **simulator-only** (never `--allow-usb`).
   - *Pros:* Immune to `curl` header spoofing and firewall drift; zero tailnet attack surface for live arming; matches the physical rule that Nick is at the unit during live sessions.
2. **Option B: Firewall-restricted tailnet allowlist (`100.100.121.19` only)**
   - Keep the Windows firewall rule restricted strictly to Mickey (`100.100.121.19` on `nononsensephl`), blocking `ILLIXIR` and all other tailnet peers.
   - *Tradeoff:* Still relies on Windows firewall state staying intact and requires either an SSH tunnel (`ssh -L 8765:127.0.0.1:8765`) or relaxing the `Host` guard. Acceptable for **simulator-only** viewing; weaker than Option A for `--allow-usb`.
3. **Option C: Explicit `--allow-host <host:port>` for simulator-only + optional arming token**
   - Add an opt-in `--allow-host` CLI flag that is **hard-rejected if `--allow-usb` is set**, allowing remote browser viewing of simulator-only mode over the existing Mickey-only firewall rule without ever opening `--allow-usb` to the network.
   - *Tradeoff:* Adds a small CLI surface; unnecessary if RustDesk or SSH local port-forwarding (`127.0.0.1:8765`) is sufficient for simulator viewing.

### Recommendation
- **Live mode (`--allow-usb`):** Adopt **Option A** — never forward the live-mode port onto the tailnet; run live sessions locally on `DESKTOP-OAURU90` (with RustDesk if needed and Nick at the E-stop). Keep logon autostart strictly simulator-only.
- **Simulator-only remote viewing from Mickey:** Dave approved **Option C** (2026-12-17). Use `--allow-host` (below) for direct browser access to `http://100.123.118.113:8765`, or RustDesk / an SSH local port-forward (`127.0.0.1:8765`) with no extra flag.

### Implemented — `serve --allow-host <HOST:PORT>` (simulator only)
- **Usage:** `lasercube-control serve --allow-host 100.123.118.113:8765` (repeatable). Each entry is added to the `Host` and `Origin` allowlist next to `127.0.0.1:<port>` and `localhost:<port>`. Entries must be bare `HOST:PORT` (no scheme, no path, port 1 to 65535); they are lowercased.
- **Hard reject with live mode:** `serve --allow-usb --allow-host ...` exits at startup with an error before any USB connect or socket bind. It is never silently ignored. Live mode stays `127.0.0.1` / `localhost` only (Option A still applies to `--allow-usb`).
- **Unchanged:** defaults (no flag means no extra hosts), the `127.0.0.1` bind, the `Origin` + `application/json` rules for POSTs, and the panic stop (`POST /api/disarm`, `POST /api/blackout` always accepted).
- **Logged:** the engine prints the extra hosts at startup and writes a `security` event to the session log.
- **Not a network boundary:** `Host` / `Origin` checks only stop *browsers* (CSRF, DNS rebinding). Any non-browser client on the tailnet can set `Host: 100.123.118.113:8765` itself. The **Windows firewall rule (TCP 8765 inbound from `100.100.121.19` only)** remains the real boundary, so keep it in place whenever the port-forward exists.
- **Tests:** `allow_host_with_allow_usb_is_a_hard_startup_error`, `run_server_refuses_allow_host_with_allow_usb_before_binding`, `allow_host_entries_are_validated_and_normalised`, `allowed_forward_host_can_view_and_drive_the_simulator`, `forward_host_is_rejected_without_allow_host`, `allow_host_does_not_open_other_hosts_or_cross_site_posts` (`src/server.rs`).
- **Rollout:** rebuilding the 8765 logon autostart on `DESKTOP-OAURU90` with this flag happens after Nick's Checklist B first light, not before.
