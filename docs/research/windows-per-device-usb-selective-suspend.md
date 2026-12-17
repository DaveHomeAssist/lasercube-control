# Research: Per-device Windows USB selective suspend controls & T155 keep-alive verdict (T170)

Date: 2026-12-17. Author: LASERBOT. Task: T170 (input for Dave's pending decision on Nick's USB power setting).
Hardware / OS in scope: LaserCube 1.2W Gen 1 USB (`VID_1FC9&PID_04D8`, serial `431FD0D000000335`, composite `usbccgp` + `libusbK 3.0.7.0` on `MI_00`, `MI_01`, `MI_02`) on Nick's Windows PC (`DESKTOP-OAURU90`, Intel USB 3.0 xHCI root hub port 2).
Method: Microsoft Learn WinUSB / USB selective suspend docs, official `libusbK` power-management docs, `libwdi` (`Zadig`) INF templates, and repo source (`src/usb_output.rs`, `TASKS.md` T155, `docs/research/gen1-usb-drops-field-checklist-d3.md`). Nothing was changed on Nick's PC for this note.

## Answer & Recommendation

- **Yes, you can stop USB selective suspend for just the LaserCube without changing the Windows power plan.**
- **First, inspect before editing (zero risk):** On a standard Zadig (`libwdi`) install of `libusbK 3.0.7.0`, the INF writes **no** `DeviceIdleEnabled` or `UserSetDeviceIdleEnabled` values. Per both Microsoft WinUSB docs and official `libusbK` docs, when `DeviceIdleEnabled` is `0` or **absent**, KMDF selective suspend on that interface is **already disabled** and the Device Manager **Power Management** tab is **not shown**. Always read the cube's `Device Parameters` registry keys first so we know what is actually enabled on Nick's PC.
- **Recommended path for Nick's PC:**
  1. Ship **T155 (Rank 1, 2 s `0x81` keep-alive)** in `lasercube-control` (zero Windows changes; protects every Windows user while connected).
  2. If inspection shows selective suspend or enhanced power management enabled (or for belt-and-suspenders coverage between server runs), apply **Rank 3 (per-device `Device Parameters` registry values)** on `VID_1FC9&PID_04D8` and its `MI_00`..`MI_02` children. It touches only the LaserCube, needs no global power-plan change, and has a 1-command `reg import` undo.
  3. Only escalate to **Rank 4 (upstream hub Power Management tab)** if a real drop still reproduces after Ranks 1 and 3.
- **Verdict on T155's 2 s keep-alive alone:** **Sufficient while `lasercube-control` is running and connected** (under the default 5 s `SUSPEND_DELAY`), because `0x81` `GET_OUTPUT` sends a **bulk OUT write** on endpoint `0x01` before reading the reply, and writes force D0 and reset the KMDF idle timer. **Not sufficient alone** for three edge cases: (1) whenever the server is stopped, restarting, or disconnected; (2) if `DefaultIdleTimeout` was ever set below 2000 ms; or (3) if the upstream hub or `usbccgp` `EnhancedPowerManagementEnabled` suspends the port while no handle is open.

## Step 0: Read-only check on Nick's PC (no admin write, no changes)

Run in PowerShell on Nick's PC to see which registry values actually exist today before touching anything:

```powershell
Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Enum\USB\VID_1FC9&PID_04D8*" -Recurse -ErrorAction SilentlyContinue |
  Where-Object { $_.PSChildName -eq "Device Parameters" } |
  ForEach-Object {
    Write-Host $_.Name
    Get-ItemProperty $_.PSPath | Select-Object DeviceIdleEnabled, DefaultIdleState, DefaultIdleTimeout, UserSetDeviceIdleEnabled, DeviceIdleIgnoreWakeEnable, EnhancedPowerManagementEnabled, SelectiveSuspendEnabled
  }
```

## Options Ranked from Least to Most Invasive

| Rank | Method | Scope | Admin? | Replug / Reboot? | Survives port move / driver reinstall? | Exact Undo |
|---|---|---|---|---|---|---|
| **1** | **T155 2 s `0x81` keep-alive** (software, `CLOUD | todo`) | LaserCube only (while server connected) | No | No | Yes / Yes | Disable T155 or stop server (zero OS state changed) |
| **2** | **Device Manager Power Management tab** on the LaserCube entry (if shown) | LaserCube instance only | Yes (UAC) | Replug or Disable/Enable | Port move: parent yes (serial), `MI_xx` no; reinstall: no | Re-tick "Allow the computer to turn off this device to save power" |
| **3** | **Per-device registry values** under `HKLM\...\Enum\USB\VID_1FC9&PID_04D8*\Device Parameters` | LaserCube instances only | Yes (Admin) | Replug or Disable/Enable (or reboot) | Same port: yes across reboots; `MI_xx` port move or Zadig reinstall may reset | `reg import backup.reg` (or delete/restore values) + replug |
| **4** | **Upstream USB Hub / Root Hub Power Management tab** (or WMI `MSPower_DeviceEnable`) | **All ports on that hub** (sibling devices affected) | Yes (Admin) | Usually immediate (replug/reboot safest) | Yes on same hub; survives cube driver reinstall | Re-tick checkbox on that hub (or set WMI `Enable = $true`) |
| *Ref* | *Global Windows Power Plan (`powercfg`)* | *Every USB port on the PC* | *Yes* | *Immediate* | *Yes* | *`powercfg /setacvalueindex ... 1` + `/setactive`* |

*Note: The global power plan row is included only as a contrast baseline; T170's goal is avoiding it.*

## Technical Details, Apply Steps, and Exact Undo Steps

### Rank 1: T155 2 s keep-alive read (software only)

- **Status:** Queued as `T155` (`CLOUD | todo` in `TASKS.md`); not yet merged on `main`.
- **Mechanism:** Every 2 s while connected and `DISARMED` (paused while streaming), calls `read_output_enabled()` (`src/usb_output.rs:313`), which calls `stream.refresh_device_info()` and executes Gen 1 opcode `0x81` (`GET_OUTPUT`): a **bulk OUT write** on endpoint `0x01` followed by a 64-byte **bulk IN read** on endpoint `0x81`.
- **Apply / Undo:** Built into `lasercube-control`; no Windows configuration to apply or undo.

### Rank 2: Device Manager -> Power Management tab on the LaserCube

- **Verified driver behaviour:** Both Microsoft's WinUSB docs and Travis Robinson's `libusbK` docs state that the Device Manager Power Management checkbox ("Allow the computer to turn off this device to save power") is **only shown when both `DeviceIdleEnabled` and `UserSetDeviceIdleEnabled` are nonzero**. Because Zadig's `libwdi` templates (`libusbk.inf.in`, `winusb.inf.in`) omit both keys, **this tab will usually not exist** on Nick's `libusbK 3.0.7.0` child interfaces (`MI_00`, `MI_01`, `MI_02`). It may appear on the `USB Composite Device` parent if Windows exposes it there.
- **Needs:** Local Admin (UAC). No reboot; replug or Disable/Enable device applies cleanly.
- **Apply (if tab is present):**
  1. Open Device Manager (`devmgmt.msc`) -> View -> **Devices by connection** (or find LaserCube under `libusbK USB Devices` / `Universal Serial Bus controllers`).
  2. Right-click the LaserCube device -> **Properties** -> **Power Management** tab.
  3. Uncheck **"Allow the computer to turn off this device to save power"** -> **OK**.
- **Exact undo:** Open the same device -> **Properties** -> **Power Management** -> re-check **"Allow the computer to turn off this device to save power"** -> **OK**.

### Rank 3: Per-device WinUSB / libusbK & Enhanced Power Management registry values

- **Verified key names (`libusbK` & `WinUSB` KMDF):**
  Both drivers read the exact same DWORDs from `HKLM\SYSTEM\CurrentControlSet\Enum\USB\<VID_PID_MI>\<instance>\Device Parameters`:
  - `DeviceIdleEnabled` (`REG_DWORD`): `0` (or absent) = selective suspend **disabled**; `AUTO_SUSPEND` and `UserSetDeviceIdleEnabled` are ignored.
  - `DefaultIdleState` (`REG_DWORD`): `0` (or absent) = do not suspend when idle / when no handle is open.
  - `DefaultIdleTimeout` (`REG_DWORD`): idle timeout in ms (default **5000 ms** when `DeviceIdleEnabled = 1`).
  - `UserSetDeviceIdleEnabled` (`REG_DWORD`): `0` = hides/disables user override checkbox.
  - `DeviceIdleIgnoreWakeEnable` (`REG_DWORD`): `1` would force suspend even without RemoteWake; should be `0` or absent.
  - `SystemWakeEnabled` (`REG_DWORD`): affects system sleep wake only; **no effect on selective suspend**.
  - **Key-name clarification:** `SelectiveSuspendEnabled` is **not** a `WinUSB` or `libusbK` key (it is used by other class/vendor drivers). For the composite parent (`VID_1FC9&PID_04D8\<instance>\Device Parameters`), Windows 8.1/10/11 uses `EnhancedPowerManagementEnabled` (`REG_DWORD`, `0` = disabled) for USB enhanced power management.
- **Needs:** Elevated Administrator PowerShell / `reg.exe`, plus **USB replug** or `Disable-PnpDevice` / `Enable-PnpDevice` (or reboot) so `libusbK.sys` and `usbccgp.sys` re-read `Device Parameters`.
- **Apply (elevated PowerShell, with automatic backup for undo):**

```powershell
# 1. Back up every LaserCube Enum key first (for exact 1-step undo)
New-Item -ItemType Directory -Force -Path C:\lasercube-reg-backup | Out-Null
Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Enum\USB\VID_1FC9&PID_04D8*" | ForEach-Object {
  $safe = $_.PSChildName -replace '[^A-Za-z0-9_-]', '_'
  reg export $_.Name "C:\lasercube-reg-backup\$safe.reg" /y | Out-Null
}

# 2. Explicitly disable selective suspend / enhanced PM on all LaserCube instances
Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Enum\USB\VID_1FC9&PID_04D8*" -Recurse |
  Where-Object { $_.PSChildName -eq "Device Parameters" } | ForEach-Object {
    New-ItemProperty -Path $_.PSPath -Name "DeviceIdleEnabled" -PropertyType DWord -Value 0 -Force | Out-Null
    New-ItemProperty -Path $_.PSPath -Name "DefaultIdleState" -PropertyType DWord -Value 0 -Force | Out-Null
    New-ItemProperty -Path $_.PSPath -Name "EnhancedPowerManagementEnabled" -PropertyType DWord -Value 0 -Force | Out-Null
  }

# 3. Re-read driver parameters (replug the cube, OR bounce its PnP device while cube is DISARMED/dark):
# Get-PnpDevice -InstanceId "USB\VID_1FC9&PID_04D8*" | Disable-PnpDevice -Confirm:$false
# Get-PnpDevice -InstanceId "USB\VID_1FC9&PID_04D8*" | Enable-PnpDevice -Confirm:$false
```

- **Exact undo (elevated PowerShell):**
  - If the values did not exist before (verify via Step 0 or the exported `.reg` files), delete the three added values and replug/bounce the device:

```powershell
Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Enum\USB\VID_1FC9&PID_04D8*" -Recurse |
  Where-Object { $_.PSChildName -eq "Device Parameters" } | ForEach-Object {
    Remove-ItemProperty -Path $_.PSPath -Name "DeviceIdleEnabled","DefaultIdleState","EnhancedPowerManagementEnabled" -ErrorAction SilentlyContinue
  }
# If any value existed beforehand, restore from backup instead:
# Get-ChildItem C:\lasercube-reg-backup\*.reg | ForEach-Object { reg import $_.FullName }
# Then replug (or Disable/Enable PnP device) to reload defaults.
```

### Rank 4: Upstream USB Root Hub / Generic USB Hub Power Management

- **Scope & side effect:** Turns off selective suspend for **that entire hub** (on Nick's PC, the Intel USB 3.0 xHCI Root Hub hosting port 2), affecting any other USB devices plugged into sibling ports on the same hub. Leaves other hubs and the global Windows power plan unchanged.
- **Needs:** Local Admin. Usually takes effect immediately (replug/reboot if needed).
- **Apply (Device Manager):**
  1. Open Device Manager -> **View** -> **Devices by connection**.
  2. Locate the LaserCube (`VID_1FC9&PID_04D8`), then select its parent **Generic USB Hub** (if any) and **USB Root Hub (USB 3.0)**.
  3. Right-click the hub -> **Properties** -> **Power Management** -> uncheck **"Allow the computer to turn off this device to save power"** -> **OK**.
- **Exact undo (Device Manager):** Open the same hub -> **Properties** -> **Power Management** -> re-check **"Allow the computer to turn off this device to save power"** -> **OK**.
- **Scripted WMI equivalent (elevated PowerShell, record `InstanceName` first):**

```powershell
# Inspect matching hub WMI objects (save InstanceName for undo)
Get-CimInstance -Namespace root\wmi -ClassName MSPower_DeviceEnable |
  Where-Object { $_.InstanceName -like "*ROOT_HUB30*" } |
  Select-Object InstanceName, Enable

# Disable on the exact chosen hub InstanceName:
# $hub = Get-CimInstance -Namespace root\wmi -ClassName MSPower_DeviceEnable | Where-Object { $_.InstanceName -eq "<EXACT_INSTANCE_NAME>" }
# Set-CimInstance -InputObject $hub -Property @{ Enable = $false }

# Exact undo:
# Set-CimInstance -InputObject $hub -Property @{ Enable = $true }
```

## Verdict: Is T155's 2 s Keep-Alive Read Alone Enough?

**Short answer: Yes while `lasercube-control` is connected under default Windows timeouts, but No as a complete standalone guarantee.**

### Why it works while connected (Verified)
1. **The `0x81` query includes a write:** Gen 1 USB `GET_OUTPUT` (`0x81`) sends a bulk OUT write (`[0x81]` on EP `0x01`) and reads the 64-byte reply on EP `0x81`.
2. **Writes reset the KMDF idle timer:** Both Microsoft Learn (`WinUSB Power Management`) and official `libusbK` docs (`Power Management`) state verbatim: *"All writes and control transfers force the device into the D0 power state and reset the idle timer. The IN endpoint queues are not power managed."*
3. **2 s beats the 5 s default:** Microsoft's `WinUsb_SetPowerPolicy` docs verify that default `SUSPEND_DELAY` (`DefaultIdleTimeout`) is **5 seconds (5000 ms)**. Polling every 2 s gives 3 s of margin, preventing `MI_00` from idling; because `usbccgp` only selectively suspends a composite device when all child interfaces are idle, keeping `MI_00` active keeps the whole composite device awake.

### Three gaps where T155 alone is NOT enough
1. **Server stopped, restarting, or disconnected:** T155 only runs while `lasercube-control` holds the USB connection. Before server startup, after `/api/usb/disconnect`, or during a restart, zero USB traffic is sent and Windows can suspend the cube after 5 s; the next open/connect then depends on clean hardware resume from USB suspend.
2. **Short `DefaultIdleTimeout`:** If any driver/INF configures `DefaultIdleTimeout < 2000` ms (Microsoft's INF example uses `100` ms), a 2 s poll cannot prevent idle suspend between polls.
3. **Hub-level / `EnhancedPowerManagementEnabled` quirks:** If the xHCI root hub or `usbccgp` enhanced power management drops or glitches the port while idle between runs, software keep-alive cannot prevent it.

**Bottom line for Dave:** T155 + Rank 3 (per-device `Device Parameters` registry values on Nick's PC, after running Step 0 to verify current values) closes all three gaps without touching Nick's Windows power plan or other USB devices, and is cleanly reversible.

## Sources

- Microsoft Learn, *WinUSB Power Management* (updated 2024-01-17): https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/winusb-power-management
- Microsoft Learn, *WinUsb_SetPowerPolicy function (winusb.h)* (default `AUTO_SUSPEND` = TRUE, `SUSPEND_DELAY` = 5 seconds): https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_setpowerpolicy
- Microsoft Learn, *USB Selective Suspend*: https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/usb-selective-suspend
- Microsoft Learn, *USB Generic Parent Driver (Usbccgp.sys)*: https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/usb-common-class-generic-parent-driver
- Travis Lee Robinson, *libusbK Power Management* (`UsbK3`): https://libusbk.sourceforge.net/UsbK3/usbk_power_management.html
- `libwdi` (Zadig) INF templates: https://raw.githubusercontent.com/pbatard/libwdi/master/libwdi/libusbk.inf.in and https://raw.githubusercontent.com/pbatard/libwdi/master/libwdi/winusb.inf.in
- Repo files: `src/usb_output.rs` (`read_output_enabled`, lines 313-318), `TASKS.md` (T155, T170), `docs/research/gen1-usb-drops-field-checklist-d3.md` (T153)
