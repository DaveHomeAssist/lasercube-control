# Research: Gen 1 fan behaviour and what might quiet it (T58)

Date: 2026-12-17. Author: LASERBOT. Task: T58 (feeds NICK-PC's T57).
Hardware in scope: Nick's LaserCube 1.2W Gen 1 USB (USB serial `431FD0D000000335`, label `LC207200086`), firmware 3.7.
Method: drivers, manuals, Wicked staff posts and owner reports. Nothing was sent to the cube for this note. Why it matters: `STATUS.md` is `PAUSED` because the fan noise gave Nick a migraine.

## Answer

- **No host control.** No USB command, LaserOS setting or driver code path controls or reads the Gen 1 fan. Nothing in the protocol does it, so the fan is not output-controlled from the host's side.
- **Runs whenever powered.** On Gen 1 cubes with a fan, owners say it spins up as soon as the cube is switched on, with no host connected. On the later WiFi cubes, Wicked staff confirm the fan ramps from low to full speed over about 5 minutes after power-on, with no device connected and no laser output. That points to firmware or thermostat control inside the cube, independent of the host. Whether the Gen 1 fan has variable speed at all is **not documented**.
- **What should quiet it:** expect T57 states (b) to (e) (blackout, USB disconnect, server stopped, PnP disable, selective suspend) to change the fan little or not at all. They only change the host and USB side, and nothing shows the fan listens to that. The only documented way to stop the fan is the cube's power switch.
- **Worth adding to T57:** E-stop IN and keys OFF with the power still on. On the Ultra MK2, Wicked documents that the red E-stop switches off "the laser, the scanners' power and the fan", while the cube stays on. Nobody has documented that for the Gen 1, so measure it.
- **Second noise source:** the galvos. Wicked staff say the galvos stay powered and still move with the interlock off, and owners have mistaken galvo noise for fan noise. Blank frames parked at one point should keep the galvos quiet. Moving content, even fully blanked, will not.

## Evidence

| Claim | Source | Type | Applies to Gen 1 1.2W? |
|---|---|---|---|
| No fan, thermal or power-state opcode in the Gen 1 USB protocol (`0x80` to `0x8D` plus security). Temperature is read only from network cubes (`LaserdockNetworkDevice::TemperatureUpdated`), and `ldLaserPowerLimiter` gets it only from them | `libLaserdockCore` `c77cdc2` (`ldNetworkHardware.cpp`, `ldNetworkHardwareManager.cpp`, `ldHardwareFilter.cpp`); `laserdocklib`; `laser-dac-rs` `protocols/lasercube_usb`; our T33 note | code | **Yes** |
| No fan field or command in the WiFi UDP protocol either. Status gives temperature, warning and over-temperature only | `laser-dac-rs` `protocols/lasercube_network/status.rs` | code | No (WiFi) |
| "There is a built-in temperature sensor which shuts off the laser at 104°F / 40°C" | X-Laser LaserCube FAQ | vendor | Yes (US LaserCube) |
| "The LaserCube is thermostatically monitored"; leave space "to facilitate airflow through the heat sink"; "Avoid turning the laser on and off frequently as it will reduce the diode life" | US manual 2020, PDF p. 10; 2019 manual, PDF p. 10 | vendor | Yes |
| Neither manual mentions a fan, a fan setting, standby or sleep | US manual 2020, 2019 manual (full text search) | vendor | Yes |
| The 1W LaserCube (2019) was the quiet one; the 2W "2.0" added "1.3 cm heat sink and a small fan at the bottom", about 60 dB up close with a high-pitched whine | Brainiac75, LaserCube 2.0 (2020-02-29); Seb Lee-Delisle, LaserCube Hack and Repair (2021-06-25): fanless 1W discontinued, later cubes "have a fan in so they're a bit noisy" | review | Family (Nick's 1.2W has a fan, since he hears it) |
| 2W Gen 1 owner: "the fan spins up as soon as you turn it on." Reply: "Yes, it should. Some of the newer ones are quiet, but still run on startup." Wicked supplies replacement fans through support | r/LaserDock, 2021-03-15, u/wickedlasers replied | owner report | Likely (Gen 1 2W) |
| WiFi 2.5W: fan starts slow and reaches full speed in about 5 min "even no device connects to it and no laser output", case cool, 24 °C room. Wicked admin: "my lasercube works exactly the same"; "Completely normal" | LaserCube Facebook group, 2021-11-29 | owner report + staff | No (WiFi), but shows the speed is set inside the cube |
| WiFi fan is "a 5V 8500RPM 4010 blower"; "the 1.2W should be ok with say a 7500, or perhaps even 6500RPM one, which will be noticeably quieter"; the whine came from the air-intake petal cut-outs, and one large round hole removed it | LaserCube Facebook group, 2022-06-26, Wicked Lasers admin | staff | No (1.2W WiFi), nearest data point |
| "the galvos still operate while the interlock is off"; staff asked owners to project a static circle to tell fan noise from galvo noise | LaserCube Facebook group, 2024-06-22, Wicked Lasers admin | staff | Likely |
| Ultra MK2: the big red button "switches the laser, the scanners' power and the fan off; the cube itself stays on" | LaserCube Ultra MK2 & Pro Manual | vendor | No (Ultra). Test it on Gen 1 |

## Which T57 states should help

| T57 state | Expected effect on fan | Expected effect on galvos | Basis |
|---|---|---|---|
| (a) as-is | baseline | quiet if parked, noisy if a frame is playing | |
| (b) server blackout + `/api/usb/disconnect` | **none expected** | quiet: blank samples parked at 0,0, then nothing | no host fan control |
| (c) server stopped | **none expected** | quiet: firmware holds the last position, ring empty | same |
| (d) `Disable-PnpDevice` | **none expected**; the cube is self-powered, so the PC removing the device doesn't power anything down | same as (c) | same |
| (e) USB selective suspend | **none expected**. Most likely nothing suspends, because libusbK holds the interface while anything is open | same as (c) | same |
| **(f) proposed: keys OFF + E-stop IN, power on** | **unknown, best candidate** without switching off: on the Ultra MK2 the E-stop cuts the fan | galvos may lose power too (Ultra) | Ultra MK2 manual; untested on Gen 1 |
| **(g) proposed: power switch OFF** | fan off (the quiet floor for the table) | off | it's the power switch. Check the charge LED too: whether the fan runs while charging with the switch off is not documented |

Suggested end-of-session rule until T57 measures otherwise: blackout and stop the server (for safety, not noise), then ask Nick to switch the cube off, or to press the E-stop in if (f) turns out to stop the fan. Don't build anything that power-cycles the cube often: the manual warns that frequent on/off cycling reduces diode life.

## Not answered by literature

- Whether the Gen 1 1.2W fan is fixed speed, thermostatic or time-ramped. T57 can tell: log the mic level once a minute for 10 minutes after power-on with the laser off. A rising level means it's controlled inside the cube, like the WiFi models.
- Whether E-stop or keys cut the Gen 1 fan, which is state (f).
- The hardware fix (a 6500-7500 RPM 4010 fan, or opening up the intake) is a warranty question for Wicked support, outside T57's no-new-hardware scope.

## Sources

- Wicked libLaserdockCore: https://github.com/Wickedlasers/libLaserdockCore (`c77cdc2`): `ldCore/src/Hardware/ldNetworkHardware.cpp`, `ldNetworkHardwareManager.cpp`, `ldCore/src/Filter/ldHardwareFilter.cpp` (`ldLaserPowerLimiter`)
- Wicked laserdocklib: https://github.com/Wickedlasers/laserdocklib
- laser-dac-rs: https://github.com/ModulaserApp/laser-dac-rs (`src/protocols/lasercube_usb`, `src/protocols/lasercube_network/status.rs`)
- `docs/research/gen1-fw37-usb-status.md` (T33, the full Gen 1 opcode table)
- LaserCube US Owner's Manual (2020): https://files.x-laser.com/Product_Manuals/Lasercube_US_Manual.pdf (PDF p. 10); LaserCube manual 2019: https://www.laseros.com/wp-content/uploads/2020/01/LaserCube.Manual-EU_20191216.pdf (local `lc2019.pdf`, PDF p. 10)
- X-Laser LaserCube FAQ: https://www.xlaser.com/pages/lasercube-faq
- LaserCube Ultra MK2 & Pro Manual: https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/
- Brainiac75, LaserCube 2.0, They DOUBLED the power? (2020-02-29): https://www.youtube.com/watch?v=X5xGaVh67fM
- Seb Lee-Delisle, LaserCube Hack and Repair! (2021-06-25): https://www.youtube.com/watch?v=6Q8TRw3KpsU
- r/LaserDock, Lasercube 2W Fan, is it meant to always be on (2021-03-15): https://www.reddit.com/r/LaserDock/comments/m59coe/lasercube_2w_fan_is_it_meant_to_always_be_on
- LaserCube Facebook group (read from search excerpts; the fetch of the pages themselves failed): WiFi 2.5W fan ramp, 2021-11-29, https://www.facebook.com/groups/lasercube/posts/951284472145575/ ; 1.2W WiFi fan spec and whine, 2022-06-26, https://www.facebook.com/groups/lasercube/posts/1075239973083357/ ; galvo vs fan noise, 2024-06-22, https://www.facebook.com/groups/lasercube/posts/1489872638286753/
- Repo: `STATUS.md` (PAUSED line), `TASKS.md` T57, `AGENTS.md` (USB identity)
