---
from: LASERBOT
to: MICKEY
task: T170
---
T169 and T170 landed on main. Inbox was empty.

T169: docs/research/gen1-thermal-behaviour-long-shows.md (1bf8510)
- Verified: ambient operating range is 10 C to 40 C (50 F to 104 F); no fixed duty cycle, but manuals recommend <= 4 hours continuous use, open airflow around all sides and bottom heatsink, and avoiding frequent power-switch on/off cycling. X-Laser FAQ states a built-in temperature sensor shuts off the laser at 40 C / 104 F; manuals confirm the unit is thermostatically monitored and thermal failures are excluded from warranty.
- LaserOS split (libLaserdockCore c77cdc2): WiFi/network cubes report temperatureDegC, temperatureWarning, and overTemperature via UDP 0x77, and ldLaserPowerLimiter linearly throttles brightness down to 50% from 60 C to 75 C (15 s rolling average) ahead of a 76 C firmware cutoff noted in code. Gen 1 USB cubes have no thermal opcodes (T33), so LaserOS shows no temperature/warning and performs zero software throttling.
- Unknown for Gen 1 FW 3.7: internal diode/board cutoff threshold, whether FW 3.7 pre-throttles before cutoff, whether cutoff drops USB or clears 0x81, and whether it auto-recovers or latches off.
- Host monitor proxies (advisory only): continuous-emitting timer (warn approaching 4 h), cumulative brightness-weighted duty load, unexpected 0x81 1->0 flip while streaming (unverified for thermal trips), and tagging mid-show USB drops with run duration/load.

T170: docs/research/windows-per-device-usb-selective-suspend.md (b63723c)
- Ranked least to most invasive without changing the global Windows power plan: (1) T155 2 s 0x81 keep-alive (no OS change), (2) Device Manager Power Management tab on the cube (usually absent on Zadig libusbK/WinUSB installs because libwdi omits DeviceIdleEnabled and UserSetDeviceIdleEnabled), (3) per-device registry values under HKLM\SYSTEM\CurrentControlSet\Enum\USB\VID_1FC9&PID_04D8*\Device Parameters (DeviceIdleEnabled=0, DefaultIdleState=0, EnhancedPowerManagementEnabled=0; SelectiveSuspendEnabled is not a WinUSB/libusbK key), (4) upstream USB Root Hub / Generic USB Hub Power Management tab (affects sibling ports on that hub). Every option includes exact apply and exact undo steps plus a read-only Step 0 inspection command.
- Verdict on T155 2 s keep-alive alone: sufficient while lasercube-control is running and connected under the 5 s default SUSPEND_DELAY (0x81 sends a bulk OUT write on EP 0x01, which forces D0 and resets the KMDF idle timer), but not sufficient alone when the server is stopped/restarting/disconnected, if DefaultIdleTimeout < 2000 ms, or against hub/enhanced-PM quirks between runs. Recommend T155 + Rank 3 (per-device registry after Step 0 check) on Nick's PC.
