# LaserCube 1.2W: USB Verification Report (2026-12-17)

Host: Windows PC DESKTOP-OAURU90. Operator confirmed both keys OFF and E-stop engaged before any check.

## Host
- Windows 10 Home 22H2 (10.0.19045.6466), 64-bit
- CPU: Intel Core i7-3770 (AMD64)

## Device (read from the device's own descriptors)
- VID:PID 1FC9:04D8, bcdDevice 1.00, bcdUSB 2.00, 1 configuration
- Manufacturer "WICKED", Product "Laserdock.", Serial "431FD0D000000335"
- Link speed: Full Speed (12 Mbit/s), on Intel USB 3.0 controller, root hub port 2
- First seen on this PC: 2026-12-17 01:07:48

## Configuration 1 (87 bytes, 3 interfaces, bus-powered, max 500 mA)
| Interface | Alt | Endpoint | Dir | Type        | Max packet | Expected? |
|-----------|-----|----------|-----|-------------|------------|-----------|
| 0         | 0   | 0x01     | OUT | Bulk        | 64         | yes       |
| 0         | 0   | 0x81     | IN  | Bulk        | 64         | yes       |
| 1         | 0   | 0x04     | OUT | Isochronous | 512        | extra     |
| 1         | 1   | 0x03     | OUT | Bulk        | 64         | yes       |
| 2         | 0   | 0x02     | OUT | Bulk        | 64         | extra     |
| 2         | 0   | 0x82     | IN  | Bulk        | 64         | extra     |
All interfaces are vendor-specific (FF/FF/00) with no interface strings.

Current state: interface 1 is on alt 0 (isochronous 0x04 ready, not bulk 0x03).
Windows has 5 pipes ready (0x01, 0x81, 0x04, 0x02, 0x82); no data has moved.

## Drivers
- Whole device: Windows composite driver (usbccgp)
- Interfaces 0, 1, 2: libusbK 3.0.7.0 (2014), self-signed driver packages
  (oem30.inf, oem36.inf, oem40.inf). libusbK service running. WinUSB not bound.
- No process is using the device (no LaserOS running). Open handles not enumerated.

## LaserOS
- Installed: partly. Uninstall entry "LaserOS64", Start Menu shortcut, and AppData
  settings/log exist, but C:\Program Files\LaserOS\ (and LaserOS.exe) is missing.
- Running: no.

## Differences from expected
1. USB serial is 431FD0D000000335, not LC207200086. LC207200086 appears in no USB
   descriptor and nowhere in LaserOS settings/log; probably the label serial only.
2. Interface 1 alt 0 has an isochronous OUT 0x04 not in the spec. Bulk 0x03 needs
   alt 1 to be selected; nothing has done that.
3. Interface 2 (Bulk 0x02 / 0x82) is not in the spec; purpose unknown.
4. Full Speed only (12 Mbit/s cap); normal for this chip family.

## What was sent to the device
Only 6 standard GET_DESCRIPTOR reads (string 0, strings 1-3, config header, full
config) through the Windows hub driver. No libusbK access, no vendor, bulk, or SET
requests, no driver changes, LaserOS not started.

Raw dump: lasercube-descriptors.txt. Script: read-lasercube-descriptors.ps1.
