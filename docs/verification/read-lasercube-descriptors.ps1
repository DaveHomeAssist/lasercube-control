# Read-only USB descriptor dump for the LaserCube (VID 1FC9 / PID 04D8).
# Uses the same hub-driver IOCTLs as Microsoft USBView:
#   IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX  (cached in the hub driver, no bus traffic)
#   IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION (standard GET_DESCRIPTOR control read only)
# It never opens the device's own driver (libusbK), never selects a configuration,
# and never sends vendor, bulk, or SET_* requests.

$ErrorActionPreference = 'Stop'
$ExpectedVid = 0x1FC9
$ExpectedPid = 0x04D8
$HubGuid = '{f18a0e88-c30c-11d0-8815-00a0c906bed8}'   # GUID_DEVINTERFACE_USB_HUB

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public static class UsbHubRead {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr sa, uint disp, uint flags, IntPtr tmpl);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool DeviceIoControl(SafeFileHandle h, uint code, [In] byte[] inBuf, int inLen, [Out] byte[] outBuf, int outLen, out int returned, IntPtr ov);

    const uint GENERIC_WRITE = 0x40000000;
    const uint FILE_SHARE_WRITE = 0x2;
    const uint OPEN_EXISTING = 3;
    const uint IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX = 0x220448;
    const uint IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION = 0x220410;

    public static SafeFileHandle OpenHub(string path) {
        SafeFileHandle h = CreateFileW(path, GENERIC_WRITE, FILE_SHARE_WRITE, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
        if (h.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateFile on hub failed");
        return h;
    }

    // Cached connection info: device descriptor + currently open pipes. No bus traffic.
    public static byte[] ConnectionInfoEx(SafeFileHandle h, int port) {
        byte[] buf = new byte[4096];
        BitConverter.GetBytes((uint)port).CopyTo(buf, 0);
        int ret;
        if (!DeviceIoControl(h, IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX, buf, buf.Length, buf, buf.Length, out ret, IntPtr.Zero))
            throw new Win32Exception(Marshal.GetLastWin32Error(), "GET_NODE_CONNECTION_INFORMATION_EX failed");
        byte[] r = new byte[ret];
        Array.Copy(buf, r, ret);
        return r;
    }

    // Standard GET_DESCRIPTOR (bmRequestType 0x80, bRequest 0x06) via the hub driver.
    public static byte[] GetDescriptor(SafeFileHandle h, int port, byte type, byte index, ushort langId, ushort length) {
        int total = 12 + length;
        byte[] buf = new byte[total];
        BitConverter.GetBytes((uint)port).CopyTo(buf, 0);
        buf[4] = 0x80;
        buf[5] = 0x06;
        BitConverter.GetBytes((ushort)((type << 8) | index)).CopyTo(buf, 6);
        BitConverter.GetBytes(langId).CopyTo(buf, 8);
        BitConverter.GetBytes(length).CopyTo(buf, 10);
        int ret;
        if (!DeviceIoControl(h, IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION, buf, total, buf, total, out ret, IntPtr.Zero))
            throw new Win32Exception(Marshal.GetLastWin32Error(), "GET_DESCRIPTOR_FROM_NODE_CONNECTION failed");
        int n = ret - 12;
        if (n < 0) n = 0;
        byte[] r = new byte[n];
        Array.Copy(buf, 12, r, 0, n);
        return r;
    }
}
'@

function U16([byte[]]$b, [int]$o) { [int]$b[$o] -bor ([int]$b[$o + 1] -shl 8) }
function U32([byte[]]$b, [int]$o) { [BitConverter]::ToUInt32($b, $o) }
function Hex([byte[]]$b) { ($b | ForEach-Object { $_.ToString('X2') }) -join ' ' }
function EpType([int]$attr) { @('Control', 'Isochronous', 'Bulk', 'Interrupt')[$attr -band 3] }
function EpText([byte[]]$b, [int]$o) {
    $addr = $b[$o + 2]; $attr = $b[$o + 3]; $mps = U16 $b ($o + 4); $intv = $b[$o + 6]
    $dir = if ($addr -band 0x80) { 'IN ' } else { 'OUT' }
    '0x{0:X2} {1}  {2,-11} wMaxPacketSize={3,-4} bInterval={4}' -f $addr, $dir, (EpType $attr), $mps, $intv
}

# ---- 1. Locate the device, its parent hub and port from PnP (read-only) ----
$dev = Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -match '^USB\\VID_1FC9&PID_04D8\\' } | Select-Object -First 1
if (-not $dev) { throw 'LaserCube (USB\VID_1FC9&PID_04D8) is not present.' }
$parent = (Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName DEVPKEY_Device_Parent).Data
$addr = [int](Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName DEVPKEY_Device_Address).Data
$loc = (Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName DEVPKEY_Device_LocationInfo).Data
if ($loc -notmatch 'Port_#0*(\d+)') { throw "Cannot parse port from LocationInfo '$loc'" }
$port = [int]$Matches[1]
if ($port -ne $addr) { throw "Port mismatch: LocationInfo port $port vs Address $addr" }
$hubPath = '\\?\' + ($parent -replace '\\', '#') + '#' + $HubGuid

"Device instance : $($dev.InstanceId)"
"Parent hub      : $parent"
"Hub port        : $port"
""

$h = [UsbHubRead]::OpenHub($hubPath)
try {
    # ---- 2. Cached connection info (no bus traffic) + safety gate ----
    $ci = [UsbHubRead]::ConnectionInfoEx($h, $port)
    $dd = $ci[4..21]
    if ($dd[0] -ne 18 -or $dd[1] -ne 1) { throw "Unexpected cached device descriptor layout: $(Hex $dd)" }
    $vid = U16 $dd 8; $pid_ = U16 $dd 10
    if ($vid -ne $ExpectedVid -or $pid_ -ne $ExpectedPid) {
        throw ('SAFETY STOP: hub port {0} holds {1:X4}:{2:X4}, not 1FC9:04D8. No requests sent.' -f $port, $vid, $pid_)
    }
    $speedNames = @('Low', 'Full', 'High', 'Super')
    $speed = $ci[23]; $nPipes = U32 $ci 27; $connStatus = U32 $ci 31
    if ($ci.Length -ne 35 + 11 * $nPipes) { "WARNING: connection info length $($ci.Length) != 35 + 11*$nPipes (layout check)" }

    "=== Cached connection info (hub driver, no bus traffic) ==="
    'Connection status : {0} (1 = DeviceConnected)' -f $connStatus
    'Speed             : {0} ({1})' -f $speed, $speedNames[$speed]
    'Device address    : {0}' -f (U16 $ci 25)
    'Current config    : {0}' -f $ci[22]
    'Open pipes        : {0}' -f $nPipes
    for ($i = 0; $i -lt $nPipes; $i++) { '   pipe {0}: {1}' -f $i, (EpText $ci (35 + 11 * $i)) }
    ""
    "=== Device descriptor (cached) ==="
    "Raw              : $(Hex $dd)"
    'bcdUSB           : {0:X4}' -f (U16 $dd 2)
    'Class/Sub/Proto  : {0:X2}/{1:X2}/{2:X2}' -f $dd[4], $dd[5], $dd[6]
    'bMaxPacketSize0  : {0}' -f $dd[7]
    'idVendor:idProduct: {0:X4}:{1:X4}' -f $vid, $pid_
    'bcdDevice        : {0:X4}' -f (U16 $dd 12)
    'iManufacturer / iProduct / iSerialNumber : {0} / {1} / {2}' -f $dd[14], $dd[15], $dd[16]
    'bNumConfigurations: {0}' -f $dd[17]
    ""

    # ---- 3. String descriptors (GET_DESCRIPTOR type 3) ----
    $strCache = @{}
    $lang = 0x0409
    $l0 = [UsbHubRead]::GetDescriptor($h, $port, 3, 0, 0, 255)
    if ($l0.Length -ge 4) { $lang = U16 $l0 2 }
    function Get-Str([int]$idx) {
        if ($idx -eq 0) { return '(none)' }
        if ($strCache.ContainsKey($idx)) { return $strCache[$idx] }
        try {
            $s = [UsbHubRead]::GetDescriptor($h, $port, 3, [byte]$idx, [uint16]$lang, 255)
            $len = [Math]::Min([int]$s[0], $s.Length)
            $txt = if ($len -gt 2) { [Text.Encoding]::Unicode.GetString($s, 2, $len - 2) } else { '' }
            $txt = '"' + $txt + '"'
        } catch { $txt = "(read failed: $($_.Exception.Message))" }
        $strCache[$idx] = $txt
        return $txt
    }
    "=== Strings (LANGID 0x{0:X4}) ===" -f $lang
    'Manufacturer  : {0}' -f (Get-Str $dd[14])
    'Product       : {0}' -f (Get-Str $dd[15])
    'Serial number : {0}' -f (Get-Str $dd[16])
    ""

    # ---- 4. Configuration descriptor (GET_DESCRIPTOR type 2): header, then full ----
    $hdr = [UsbHubRead]::GetDescriptor($h, $port, 2, 0, 0, 9)
    $totalLen = U16 $hdr 2
    $cfg = [UsbHubRead]::GetDescriptor($h, $port, 2, 0, 0, [uint16]$totalLen)
    "=== Configuration descriptor ($($cfg.Length) of $totalLen bytes) ==="
    $o = 0
    while ($o + 1 -lt $cfg.Length) {
        $bl = [int]$cfg[$o]; $bt = [int]$cfg[$o + 1]
        if ($bl -lt 2 -or $o + $bl -gt $cfg.Length) { "  malformed descriptor at offset $o (bLength=$bl)"; break }
        switch ($bt) {
            2 { 'CONFIG  wTotalLength={0} bNumInterfaces={1} bConfigurationValue={2} iConfiguration={3} {4} bmAttributes=0x{5:X2} MaxPower={6} mA' -f (U16 $cfg ($o + 2)), $cfg[$o + 4], $cfg[$o + 5], $cfg[$o + 6], (Get-Str $cfg[$o + 6]), $cfg[$o + 7], (2 * $cfg[$o + 8]) }
            4 { '  INTERFACE {0} alt {1}  endpoints={2}  class {3:X2}/{4:X2}/{5:X2}  iInterface={6} {7}' -f $cfg[$o + 2], $cfg[$o + 3], $cfg[$o + 4], $cfg[$o + 5], $cfg[$o + 6], $cfg[$o + 7], $cfg[$o + 8], (Get-Str $cfg[$o + 8]) }
            5 { '      ENDPOINT {0}' -f (EpText $cfg $o) }
            11 { '  IAD firstInterface={0} count={1} class {2:X2}/{3:X2}/{4:X2}' -f $cfg[$o + 2], $cfg[$o + 3], $cfg[$o + 4], $cfg[$o + 5], $cfg[$o + 6] }
            default { '  other descriptor type 0x{0:X2} len {1}: {2}' -f $bt, $bl, (Hex $cfg[$o..($o + $bl - 1)]) }
        }
        $o += $bl
    }
    ""
    "Raw config descriptor:"
    for ($i = 0; $i -lt $cfg.Length; $i += 16) { '  {0:X4}: {1}' -f $i, (Hex $cfg[$i..([Math]::Min($i + 15, $cfg.Length - 1))]) }
}
finally {
    $h.Dispose()
}
