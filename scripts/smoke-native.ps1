<#
.SYNOPSIS
  Smoke test the native Windows shell + engine (simulator only; --allow-usb is never passed).

.DESCRIPTION
  -BinDir    folder holding "Laser Live.exe" (or lasercube-shell.exe) and lasercube-control.exe
  -Zip       alternatively, the portable zip; it is expanded and its top folder is used
  -Installer optional; the setup .exe is installed silently into a temp folder,
             checked, and uninstalled again

  Checks:
    1. Layout: both exes, Launch Laser Live.cmd, THIRD-PARTY-NOTICES (LGPL-2.1, libusb URL).
    2. Shell --version.
    3. Shell --self-test on 18765/19000 (exit 0 = pass).
    4. Crash test: shell --headless on 18766/19001, wait for READY / DISARMED,
       Stop-Process -Force the shell; the supervisor must see stdin EOF and the
       port must stop answering within 10 s, and no lasercube-control.exe for
       that port may remain.
    5. Engine-only: lasercube-control.exe serve on 18767/19002 reports
       output_state=disarmed and allow_usb=false.
    6. (with -Installer) silent per-user install, files + Start Menu shortcut, silent uninstall.

.EXAMPLE
  ./scripts/smoke-native.ps1 -Zip dist/laser-live-windows-x64.zip -Installer dist/laser-live-windows-x64-setup.exe
#>
[CmdletBinding()]
param(
  [string]$BinDir,
  [string]$Zip,
  [string]$Installer
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$SelfTestPort = 18765; $SelfTestOsc = 19000
$CrashPort = 18766; $CrashOsc = 19001
$EnginePort = 18767; $EngineOsc = 19002

$script:Failed = $false
function Write-Pass([string]$Message) { Write-Host "PASS: $Message" }
function Write-Fail([string]$Message) { Write-Host "FAIL: $Message"; $script:Failed = $true }

$logDir = Join-Path ([System.IO.Path]::GetTempPath()) ("lasercube-native-smoke-" + [System.Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$expandDir = $null
$started = New-Object System.Collections.Generic.List[System.Diagnostics.Process]

# Read a log that a running process may still hold open for writing.
function Read-SharedText([string]$Path) {
  if (-not (Test-Path -LiteralPath $Path)) { return '' }
  try {
    $fs = [System.IO.File]::Open($Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete)
    try {
      $reader = New-Object System.IO.StreamReader($fs)
      return $reader.ReadToEnd()
    } finally {
      $fs.Dispose()
    }
  } catch {
    return ''
  }
}

function Show-Log([string]$Path) {
  if (Test-Path -LiteralPath $Path) {
    Write-Host "----- $(Split-Path -Leaf $Path) -----"
    $lines = @((Read-SharedText $Path) -split "`r?`n")
    $lines | Select-Object -Last 80 | ForEach-Object { Write-Host $_ }
    Write-Host '-----'
  }
}

function Test-PortListening([int]$Port) {
  $client = New-Object System.Net.Sockets.TcpClient
  try {
    $task = $client.ConnectAsync('127.0.0.1', $Port)
    if (-not $task.Wait(750)) { return $false }
    return $client.Connected
  } catch {
    return $false
  } finally {
    $client.Dispose()
  }
}

function Get-State([int]$Port) {
  # Invoke-WebRequest sends Host: 127.0.0.1:PORT, which the server's Host check accepts.
  try {
    $resp = Invoke-WebRequest -Uri "http://127.0.0.1:$Port/api/state" -UseBasicParsing -TimeoutSec 2
    if ($resp.StatusCode -eq 200) { return ($resp.Content | ConvertFrom-Json) }
  } catch {
    return $null
  }
  return $null
}

function Get-EngineProcsOnPort([int]$Port) {
  $procs = @(Get-CimInstance Win32_Process -Filter "Name='lasercube-control.exe'" -ErrorAction SilentlyContinue)
  return @($procs | Where-Object { $_.CommandLine -and $_.CommandLine -match "--port\s+$Port(\s|$)" })
}

function Start-Logged {
  param([string]$FilePath, [string[]]$Arguments, [string]$Name)
  $out = Join-Path $logDir "$Name.out.log"
  $err = Join-Path $logDir "$Name.err.log"
  $p = Start-Process -FilePath $FilePath -ArgumentList $Arguments -WorkingDirectory (Split-Path -Parent $FilePath) `
    -NoNewWindow -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
  $null = $p.Handle  # cache the handle so ExitCode is available after exit
  $started.Add($p)
  return [pscustomobject]@{ Process = $p; Out = $out; Err = $err }
}

function Assert-DisarmedState($State, [string]$Label) {
  if ($State.output_state -eq 'disarmed') { Write-Pass "$Label DISARMED" } else { Write-Fail "$Label output_state=$($State.output_state), expected disarmed" }
  if ($State.allow_usb -eq $false) { Write-Pass "$Label allow_usb=false" } else { Write-Fail "$Label allow_usb=$($State.allow_usb), expected false" }
}

function Invoke-BinDirSmoke([string]$Dir) {
  $shell = Join-Path $Dir 'Laser Live.exe'
  if (-not (Test-Path -LiteralPath $shell)) { $shell = Join-Path $Dir 'lasercube-shell.exe' }
  $engine = Join-Path $Dir 'lasercube-control.exe'

  # --- 1. Layout ---
  if (-not (Test-Path -LiteralPath $shell)) { throw "Missing shell exe in $Dir" }
  if (-not (Test-Path -LiteralPath $engine)) { throw "Missing $engine" }
  Write-Pass "binaries present: $Dir"
  $cmd = Join-Path $Dir 'Launch Laser Live.cmd'
  if (Test-Path -LiteralPath $cmd) { Write-Pass 'Launch Laser Live.cmd present' } else { Write-Fail "Missing $cmd" }
  $lock = Join-Path $Dir 'PAUSE.json'
  if (-not (Test-Path -LiteralPath $lock -PathType Leaf)) {
    Write-Fail "Missing $lock (Source > Hardware USB needs it)"
  } else {
    $committed = Get-Content -Raw -LiteralPath (Join-Path (Split-Path -Parent $PSScriptRoot) 'PAUSE.json') | ConvertFrom-Json
    $packaged = Get-Content -Raw -LiteralPath $lock | ConvertFrom-Json
    if ($packaged.paused -eq $committed.paused) { Write-Pass "PAUSE.json present, paused=$($packaged.paused)" } else { Write-Fail "PAUSE.json paused=$($packaged.paused), repo says $($committed.paused)" }
  }
  $notices = Join-Path $Dir 'THIRD-PARTY-NOTICES'
  if (-not (Test-Path -LiteralPath $notices)) {
    Write-Fail "Missing $notices"
  } else {
    $text = Get-Content -Raw -LiteralPath $notices
    if ($text -match 'LGPL-2\.1' -and $text -match 'https://github\.com/libusb/libusb') {
      Write-Pass 'THIRD-PARTY-NOTICES has LGPL-2.1 and libusb source URL'
    } else {
      Write-Fail 'THIRD-PARTY-NOTICES missing LGPL-2.1 or libusb source URL'
    }
  }

  # --- 2. --version ---
  $v = Start-Logged -FilePath $shell -Arguments @('--version') -Name 'version'
  if ($v.Process.WaitForExit(15000) -and $v.Process.ExitCode -eq 0) {
    Write-Pass ("shell --version: " + (Read-SharedText $v.Out).Trim())
  } else {
    Show-Log $v.Out; Show-Log $v.Err
    Write-Fail 'shell --version'
  }

  # --- 3. --self-test ---
  Write-Host "== self-test on port $SelfTestPort"
  $st = Start-Logged -FilePath $shell -Arguments @('--self-test', '--port', "$SelfTestPort", '--osc-port', "$SelfTestOsc") -Name 'self-test'
  if (-not $st.Process.WaitForExit(90000)) {
    Stop-Process -Id $st.Process.Id -Force -ErrorAction SilentlyContinue
    Show-Log $st.Out; Show-Log $st.Err
    Write-Fail 'shell --self-test timed out after 90 s'
  } elseif ($st.Process.ExitCode -ne 0) {
    Show-Log $st.Out; Show-Log $st.Err
    Write-Fail "shell --self-test exit code $($st.Process.ExitCode)"
  } else {
    Write-Host (Read-SharedText $st.Out)
    Write-Pass 'shell --self-test'
  }
  if (Test-PortListening $SelfTestPort) { Write-Fail "port $SelfTestPort still listening after --self-test" }

  # --- 4. Crash test ---
  Write-Host "== crash test on port $CrashPort"
  $hl = Start-Logged -FilePath $shell -Arguments @('--headless', '--port', "$CrashPort", '--osc-port', "$CrashOsc") -Name 'headless'
  $ready = $false
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline) {
    if ((Read-SharedText $hl.Out) -match '(?m)^READY port=') { $ready = $true; break }
    $s = Get-State $CrashPort
    if ($s -and $s.output_state -eq 'disarmed') { $ready = $true; break }
    if ($hl.Process.HasExited) { break }
    Start-Sleep -Milliseconds 200
  }
  if (-not $ready) {
    Show-Log $hl.Out; Show-Log $hl.Err
    Write-Fail "--headless never became READY / DISARMED on $CrashPort"
  } else {
    Write-Pass "--headless READY on $CrashPort"
    $s = Get-State $CrashPort
    if ($s) { Assert-DisarmedState $s 'headless engine' } else { Write-Fail "/api/state on $CrashPort did not answer after READY" }

    Stop-Process -Id $hl.Process.Id -Force
    $null = $hl.Process.WaitForExit(5000)
    Write-Host "   killed shell pid $($hl.Process.Id) with Stop-Process -Force"

    $closed = $false
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline) {
      if (-not (Test-PortListening $CrashPort)) { $closed = $true; break }
      Start-Sleep -Milliseconds 200
    }
    if ($closed) {
      Write-Pass "port $CrashPort closed after the shell was killed"
    } else {
      Show-Log $hl.Out; Show-Log $hl.Err
      Write-Fail "port $CrashPort still listening 10 s after the shell was killed"
    }

    $left = @()
    $deadline = (Get-Date).AddSeconds(5)
    do {
      $left = @(Get-EngineProcsOnPort $CrashPort)
      if ($left.Count -eq 0) { break }
      Start-Sleep -Milliseconds 200
    } while ((Get-Date) -lt $deadline)
    if ($left.Count -eq 0) {
      Write-Pass "no lasercube-control.exe left for port $CrashPort"
    } else {
      $left | ForEach-Object { Write-Host "   pid $($_.ProcessId): $($_.CommandLine)" }
      Write-Fail "lasercube-control.exe still running for port ${CrashPort}: $(($left | ForEach-Object { $_.ProcessId }) -join ', ')"
    }
  }

  # --- 5. Engine-only ---
  Write-Host "== engine-only serve on port $EnginePort"
  $en = Start-Logged -FilePath $engine -Arguments @('serve', '--port', "$EnginePort", '--osc-port', "$EngineOsc") -Name 'engine'
  $state = $null
  $deadline = (Get-Date).AddSeconds(15)
  while ((Get-Date) -lt $deadline) {
    $state = Get-State $EnginePort
    if ($state) { break }
    if ($en.Process.HasExited) { break }
    Start-Sleep -Milliseconds 150
  }
  if ($state) {
    Assert-DisarmedState $state 'engine'
  } else {
    Show-Log $en.Out; Show-Log $en.Err
    Write-Fail "engine /api/state did not respond on $EnginePort"
  }
  if (-not $en.Process.HasExited) { Stop-Process -Id $en.Process.Id -Force -ErrorAction SilentlyContinue }
}

function Invoke-InstallerSmoke([string]$SetupExe) {
  Write-Host "== installer: $SetupExe"
  $installDir = Join-Path $logDir 'install'
  $logFile = Join-Path $logDir 'setup.log'
  $p = Start-Process -FilePath $SetupExe -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$installDir`"", "/LOG=`"$logFile`"") -PassThru
  $null = $p.Handle
  if (-not $p.WaitForExit(180000)) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue; Write-Fail 'installer timed out'; return }
  if ($p.ExitCode -ne 0) { Show-Log $logFile; Write-Fail "installer exit code $($p.ExitCode)"; return }
  foreach ($f in @('Laser Live.exe', 'lasercube-control.exe', 'PAUSE.json', 'THIRD-PARTY-NOTICES', 'unins000.exe')) {
    if (Test-Path -LiteralPath (Join-Path $installDir $f)) { Write-Pass "installed $f" } else { Write-Fail "installer did not install $f" }
  }
  $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Laser Live.lnk'
  if (Test-Path -LiteralPath $lnk) { Write-Pass 'Start Menu shortcut created' } else { Write-Fail "Start Menu shortcut missing: $lnk" }
  $desktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Laser Live.lnk'
  if (Test-Path -LiteralPath $desktopLnk) { Write-Fail 'desktop shortcut created although the task is unchecked by default' } else { Write-Pass 'no desktop shortcut by default' }
  $run = Get-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -ErrorAction SilentlyContinue
  if ($run -and ($run.PSObject.Properties.Name | Where-Object { $_ -like '*LaserCube*' })) { Write-Fail 'installer added a Run (autostart) entry' } else { Write-Pass 'no autostart Run entry' }

  $unins = Join-Path $installDir 'unins000.exe'
  if (Test-Path -LiteralPath $unins) {
    $u = Start-Process -FilePath $unins -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -PassThru
    $null = $u.WaitForExit(60000)
    # The uninstaller re-launches itself from %TEMP%; wait for the files to go.
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline -and (Test-Path -LiteralPath (Join-Path $installDir 'Laser Live.exe'))) { Start-Sleep -Milliseconds 500 }
    if (Test-Path -LiteralPath (Join-Path $installDir 'Laser Live.exe')) { Write-Fail 'uninstaller left Laser Live.exe behind' } else { Write-Pass 'silent uninstall removed the app' }
    if (Test-Path -LiteralPath $lnk) { Write-Fail 'uninstaller left the Start Menu shortcut' } else { Write-Pass 'Start Menu shortcut removed' }
  }
}

try {
  if ($Zip) {
    $expandDir = Join-Path $logDir 'zip'
    Expand-Archive -LiteralPath $Zip -DestinationPath $expandDir -Force
    $inner = Join-Path $expandDir ([System.IO.Path]::GetFileNameWithoutExtension($Zip))
    if (-not (Test-Path -LiteralPath $inner)) { throw "Zip has no top folder named $(Split-Path -Leaf $inner)" }
    $BinDir = $inner
  }
  if (-not $BinDir) { throw 'Pass -BinDir or -Zip' }
  Invoke-BinDirSmoke -Dir (Resolve-Path -LiteralPath $BinDir).Path
  if ($Installer) { Invoke-InstallerSmoke -SetupExe (Resolve-Path -LiteralPath $Installer).Path }
} catch {
  Write-Fail $_.Exception.Message
} finally {
  foreach ($p in $started) {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
  }
  foreach ($port in @($SelfTestPort, $CrashPort, $EnginePort)) {
    Get-EngineProcsOnPort $port | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  }
  Start-Sleep -Milliseconds 300
  Remove-Item -LiteralPath $logDir -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ''
if ($script:Failed) {
  Write-Host 'FAIL: native smoke test'
  exit 1
}
Write-Host 'PASS: native smoke test'
exit 0
