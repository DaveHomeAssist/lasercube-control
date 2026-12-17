<#
.SYNOPSIS
  One-command webcam connection test for Nick's PC (DESKTOP-OAURU90).

.DESCRIPTION
  Read-only check that any chat/Claude session can run:
    1. Scans Plug and Play for camera / imaging devices and flags USB devices in an error state
       (e.g. the Genesys hub 05E3:0606).
    2. Lists video capture devices via Windows' own camera API (WinRT, no installs needed).
    3. Grabs ONE still frame to verification\webcam\ and reports its resolution.
    4. Prints a PASS / FAIL report (or JSON with -Json).

  Nothing is installed and no drivers or system settings are changed. Exposure settings
  (-ExposureMs) apply only to this capture session and are released when the script exits.
  Does not touch the LaserCube (1FC9:04D8), lasercube-control, or ports 8765/8766/9000/9001.

.PARAMETER Device
  Substring of the camera name to use. Default: first camera found.

.PARAMETER OutDir
  Where frames are written. Default: <repo>\verification\webcam

.PARAMETER ExposureMs
  If set, turns off auto exposure and uses this exposure time (ms) for the test frame.
  Useful for keeping laser dots on the wall from blowing out.

.PARAMETER Preview
  After the test, opens the Windows Camera app for a live view (viewable over RustDesk).

.PARAMETER Json
  Output the report as JSON instead of text.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\webcam-check\Test-Webcam.ps1
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\webcam-check\Test-Webcam.ps1 -ExposureMs 5 -Preview
#>
[CmdletBinding()]
param(
    [string]$Device,
    [string]$OutDir,
    [double]$ExposureMs,
    [switch]$Preview,
    [switch]$Json,
    # Live stream from Start-WebcamStream.ps1. When it answers, frames come from it (the camera can only be open once).
    [string]$StreamUrl = 'http://100.123.118.113:8770',
    # Only open a live view (stream page if the stream runs, else the Windows Camera app) and report which.
    [switch]$PreviewOnly
)

function Test-Stream {
    try {
        $r = [Net.WebRequest]::Create("$StreamUrl/snapshot.jpg"); $r.Timeout = 3000
        $resp = $r.GetResponse(); $ok = $resp.ContentType -eq 'image/jpeg'; $resp.Close(); $ok
    }
    catch { $false }
}

if ($PreviewOnly) {
    if (Test-Stream) { Start-Process "$StreamUrl/"; $kind = 'stream' } else { Start-Process 'microsoft.windows.camera:'; $kind = 'camera_app' }
    if ($Json) { @{ preview = $kind } | ConvertTo-Json } else { "Preview opened: $kind" }
    exit 0
}

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $OutDir) { $OutDir = Join-Path $repoRoot 'verification\webcam' }

$report = [ordered]@{
    result          = 'FAIL'
    host            = $env:COMPUTERNAME
    time            = (Get-Date).ToString('s')
    pnpCameras      = @()
    usbErrors       = @()
    captureDevices  = @()
    deviceUsed      = $null
    framePath       = $null
    resolution      = $null
    exposure        = 'auto'
    problems        = @()
}

# ---------- 1. Plug and Play scan ----------
$pnp = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue
$report.pnpCameras = @($pnp | Where-Object {
        $_.Class -in 'Camera', 'Image' -and $_.FriendlyName -notmatch 'EPSON|scanner|printer'
    } | ForEach-Object { [ordered]@{ name = $_.FriendlyName; class = $_.Class; status = "$($_.Status)"; id = $_.InstanceId } })

$report.usbErrors = @($pnp | Where-Object {
        $_.Status -ne 'OK' -and ($_.InstanceId -like 'USB\*' -or $_.Class -in 'USB', 'Camera', 'Image') -and
        $_.InstanceId -notmatch 'VID_1FC9&PID_04D8'
    } | ForEach-Object { [ordered]@{ name = $_.FriendlyName; status = "$($_.Status)"; id = $_.InstanceId } })

foreach ($e in $report.usbErrors) {
    $hint = if ($e.id -match 'VID_05E3') { ' (Genesys hub: if the webcam is on this hub, move it to a rear motherboard port)' } else { '' }
    $report.problems += "USB device in error: $($e.name) [$($e.id)]$hint"
}

# ---------- 2a. Running live stream: take the frame from it ----------
$viaStream = Test-Stream
if ($viaStream) {
    try {
        New-Item -ItemType Directory -Force $OutDir | Out-Null
        $path = Join-Path (Resolve-Path $OutDir).Path "frame-$(Get-Date -Format 'yyyyMMdd-HHmmss').jpg"
        (New-Object Net.WebClient).DownloadFile("$StreamUrl/snapshot.jpg", $path)
        $report.framePath = $path
        $report.deviceUsed = "live stream $StreamUrl"
        $report.exposure = 'set by the stream'
        Add-Type -AssemblyName System.Drawing
        $img = [System.Drawing.Image]::FromFile($path)
        try { $report.resolution = "$($img.Width)x$($img.Height)" } finally { $img.Dispose() }
        if ($PSBoundParameters.ContainsKey('ExposureMs')) { $report.problems += 'ExposureMs ignored: the live stream owns the camera (restart it with -ExposureMs).' }
    }
    catch { $report.problems += "Stream snapshot failed: $($_.Exception.Message)" }
}

# ---------- 2b. WinRT capture device list ----------
if (-not $viaStream) {
try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Devices.Enumeration.DeviceInformation, Windows.Devices.Enumeration, ContentType = WindowsRuntime]
    $null = [Windows.Media.Capture.MediaCapture, Windows.Media.Capture, ContentType = WindowsRuntime]
    $null = [Windows.Media.Capture.MediaCaptureInitializationSettings, Windows.Media.Capture, ContentType = WindowsRuntime]
    $null = [Windows.Media.MediaProperties.ImageEncodingProperties, Windows.Media.MediaProperties, ContentType = WindowsRuntime]
    $null = [Windows.Storage.StorageFolder, Windows.Storage, ContentType = WindowsRuntime]

    $ext = [System.WindowsRuntimeSystemExtensions].GetMethods()
    $asTaskOp = $ext | Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
    $asTaskAct = $ext | Where-Object { $_.Name -eq 'AsTask' -and -not $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' } | Select-Object -First 1

    function Wait-Op($op, [Type]$type) {
        $t = $asTaskOp.MakeGenericMethod($type).Invoke($null, @($op))
        if (-not $t.Wait(15000)) { throw 'Timed out waiting for camera API' }
        $t.Result
    }
    function Wait-Act($op) {
        $t = $asTaskAct.Invoke($null, @($op))
        if (-not $t.Wait(15000)) { throw 'Timed out waiting for camera API' }
    }

    $devs = Wait-Op ([Windows.Devices.Enumeration.DeviceInformation]::FindAllAsync(
            [Windows.Devices.Enumeration.DeviceClass]::VideoCapture)) ([Windows.Devices.Enumeration.DeviceInformationCollection])
    $report.captureDevices = @($devs | ForEach-Object { [ordered]@{ name = $_.Name; enabled = $_.IsEnabled; id = $_.Id } })

    $chosen = $devs | Where-Object { $_.IsEnabled -and (-not $Device -or $_.Name -like "*$Device*") } | Select-Object -First 1
    if (-not $chosen) {
        $report.problems += if ($Device) { "No enabled camera matching '$Device'." } else { 'Windows sees no video capture device.' }
    }
    else {
        $report.deviceUsed = $chosen.Name

        # ---------- 3. Grab one frame ----------
        $settings = New-Object Windows.Media.Capture.MediaCaptureInitializationSettings
        $settings.VideoDeviceId = $chosen.Id
        $settings.StreamingCaptureMode = [Windows.Media.Capture.StreamingCaptureMode]::Video
        $mc = New-Object Windows.Media.Capture.MediaCapture
        try {
            Wait-Act ($mc.InitializeAsync($settings))

            if ($PSBoundParameters.ContainsKey('ExposureMs')) {
                $ec = $mc.VideoDeviceController.ExposureControl
                if ($ec.Supported) {
                    Wait-Act ($ec.SetAutoAsync($false))
                    $want = [TimeSpan]::FromMilliseconds($ExposureMs)
                    if ($want -lt $ec.Min) { $want = $ec.Min }; if ($want -gt $ec.Max) { $want = $ec.Max }
                    Wait-Act ($ec.SetValueAsync($want))
                    $report.exposure = "manual $([math]::Round($want.TotalMilliseconds,3)) ms (range $($ec.Min.TotalMilliseconds)-$($ec.Max.TotalMilliseconds) ms)"
                }
                else { $report.exposure = 'auto (camera does not support manual exposure)'; $report.problems += 'Manual exposure not supported by this camera.' }
            }
            Start-Sleep -Milliseconds 800   # let auto exposure / white balance settle

            New-Item -ItemType Directory -Force $OutDir | Out-Null
            $name = "frame-$(Get-Date -Format 'yyyyMMdd-HHmmss').jpg"
            $folder = Wait-Op ([Windows.Storage.StorageFolder]::GetFolderFromPathAsync((Resolve-Path $OutDir).Path)) ([Windows.Storage.StorageFolder])
            $file = Wait-Op ($folder.CreateFileAsync($name, [Windows.Storage.CreationCollisionOption]::ReplaceExisting)) ([Windows.Storage.StorageFile])
            Wait-Act ($mc.CapturePhotoToStorageFileAsync([Windows.Media.MediaProperties.ImageEncodingProperties]::CreateJpeg(), $file))
            $report.framePath = $file.Path
        }
        finally { $mc.Dispose() }

        Add-Type -AssemblyName System.Drawing
        $img = [System.Drawing.Image]::FromFile($report.framePath)
        try { $report.resolution = "$($img.Width)x$($img.Height)" } finally { $img.Dispose() }
    }
}
catch {
    $msg = $_.Exception.InnerException.Message; if (-not $msg) { $msg = $_.Exception.Message }
    if ($msg -match 'denied|0x80070005') { $msg += ' (check Settings > Privacy > Camera: allow desktop apps)' }
    if ($msg -match '0xC00D3704|in use') { $msg += ' (camera is busy: close the Camera app / other apps using it)' }
    $report.problems += "Capture failed: $msg"
}
}

if ($report.framePath -and (Test-Path $report.framePath)) { $report.result = 'PASS' }

# ---------- 4. Report ----------
if ($Json) { $report | ConvertTo-Json -Depth 5 }
else {
    "WEBCAM CHECK: $($report.result)   ($($report.host), $($report.time))"
    "  Camera used : $(if ($report.deviceUsed) { $report.deviceUsed } else { 'none' })"
    "  Frame       : $(if ($report.framePath) { $report.framePath } else { 'none' })"
    "  Resolution  : $(if ($report.resolution) { $report.resolution } else { '-' })"
    "  Exposure    : $($report.exposure)"
    "  Cameras (WinRT): $(if ($report.captureDevices.Count) { ($report.captureDevices | ForEach-Object { $_.name }) -join '; ' } else { 'none' })"
    "  Cameras (PnP)  : $(if ($report.pnpCameras.Count) { ($report.pnpCameras | ForEach-Object { "$($_.name) [$($_.status)]" }) -join '; ' } else { 'none' })"
    if ($report.problems.Count) { '  Problems:'; $report.problems | ForEach-Object { "   - $_" } }
}

if ($Preview -and $report.result -eq 'PASS') { Start-Process 'microsoft.windows.camera:' }
if ($report.result -ne 'PASS') { exit 1 }

