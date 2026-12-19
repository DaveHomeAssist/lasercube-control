<#
.SYNOPSIS
  One-command update for Nick's computers (DESKTOP-OAURU90 or illixir): pull
  main, build release, run the tests, restart the 8765 simulator, print the
  commit and the hardware lock state.

  Needs a source checkout and a Rust toolchain on the machine. The default
  -AllowHost is picked from $env:COMPUTERNAME (see $KnownHosts below); on an
  unknown machine the simulator answers on 127.0.0.1/localhost only.

.DESCRIPTION
  Simulator only. This script never arms the cube, never passes --allow-usb,
  and only ever sends /api/blackout (before stopping the old simulator).
  It refuses to do anything if a live engine (--allow-usb) or a walkthrough
  is running, or if any other lasercube-control process would block the build.

  Run from anywhere:
    powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\nickt\Code\lasercube-control\tools\nick-pc\update.ps1

  Exit codes: 0 all good, 1 refused or failed (the summary says which step).
#>
param(
  [string]$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path,
  [int]$Port = 8765,
  [int]$OscPort = 9000,
  [string]$AllowHost = '',
  [switch]$SkipTests,
  [switch]$NoRestart
)

$ErrorActionPreference = 'Continue'

# Nick's two computers and their nononsensephl tailnet addresses.
$KnownHosts = [ordered]@{
  'DESKTOP-OAURU90' = '100.123.118.113'  # Nick's desktop (Gate 2A/2B)
  'ILLIXIR'         = '100.110.94.100'   # Nick's Lenovo laptop (live test 2026-12-18)
}
$machine = [string]$env:COMPUTERNAME
if (-not $machine) { $machine = [System.Net.Dns]::GetHostName() }
$machine = $machine.ToUpperInvariant()
if (-not $PSBoundParameters.ContainsKey('AllowHost') -and $KnownHosts.Contains($machine)) {
  $AllowHost = "$($KnownHosts[$machine]):$Port"
}
$onWindows = ($PSVersionTable.PSVersion.Major -lt 6) -or $IsWindows
$exeName = if ($onWindows) { 'lasercube-control.exe' } else { 'lasercube-control' }
$exe = Join-Path (Join-Path (Join-Path $Repo 'target') 'release') $exeName
$base = "http://127.0.0.1:$Port"
$logs = Join-Path $Repo 'logs'
New-Item -ItemType Directory -Force $logs | Out-Null

$summary = [ordered]@{}
$summary['Machine'] = if ($KnownHosts.Contains($machine)) { $machine } else { "$machine (not one of Nick's known computers)" }
function Say([string]$m) { Write-Host ("[update] " + $m) }
function Fail([string]$step, [string]$why) {
  $summary['RESULT'] = "FAILED at $step"
  Say "FAILED at ${step}: $why"
  Show-Summary
  exit 1
}

function Get-LcProcs {
  # Every running lasercube-control process with its command line.
  if ($onWindows) {
    Get-CimInstance Win32_Process -Filter "Name='lasercube-control.exe'" -ErrorAction SilentlyContinue |
      ForEach-Object { [pscustomobject]@{ Id = [int]$_.ProcessId; CommandLine = [string]$_.CommandLine } }
  } else {
    Get-Process -Name 'lasercube-control' -ErrorAction SilentlyContinue |
      ForEach-Object { [pscustomobject]@{ Id = $_.Id; CommandLine = [string]$_.CommandLine } }
  }
}

function Test-OurSimulator($p) {
  # The simulator this script owns: `serve` on $Port without --allow-usb.
  $c = ' ' + $p.CommandLine + ' '
  if ($c -notmatch '\sserve\s') { return $false }
  if ($c -match '--allow-usb') { return $false }
  if ($c -match "--port[\s=]+(\d+)") { return ([int]$Matches[1] -eq $Port) }
  return ($Port -eq 8765)
}

function Get-State {
  try { Invoke-RestMethod -Uri "$base/api/state" -TimeoutSec 2 } catch { $null }
}

function Get-PausedLines {
  # T195: the one hardware lock is PAUSE.json; ask the program itself (same
  # rule as the server: missing or unreadable counts as locked, origin/main checked).
  $out = @()
  $exe = Join-Path $Repo 'target\release\lasercube-control.exe'
  if (-not (Test-Path $exe)) { return ,@('no built program to ask: treat the cube as LOCKED') }
  $lines = & $exe pause status --dir $Repo 2>&1 | ForEach-Object { "$_" }
  if (-not $lines -or -not ($lines[0] -eq 'hardware unlocked')) {
    foreach ($l in $lines) { if ($l -ne 'HARDWARE LOCKED') { $out += $l } }
    if ($out.Count -eq 0) { $out += 'pause status gave no answer: treat the cube as LOCKED' }
  }
  return ,$out
}

function Show-Summary {
  $head = (git -C $Repo log -1 --format='%h %s' 2>$null)
  $summary['Commit'] = $head
  $paused = Get-PausedLines
  if ($paused.Count -gt 0) {
    $summary['LOCKED'] = 'YES. Nothing may run on the cube until the lock is cleared (pause clear).'
    $i = 0
    foreach ($l in $paused) { $i++; $summary["  lock $i"] = $l }
  } else {
    $summary['LOCKED'] = 'no'
  }
  Write-Host ''
  Write-Host '================ LaserCube update ================'
  foreach ($k in $summary.Keys) { Write-Host ("{0,-14} {1}" -f $k, $summary[$k]) }
  Write-Host '=================================================='
}

Say "repo: $Repo"
if (-not (Test-Path (Join-Path $Repo '.git'))) { Fail 'repo check' "$Repo is not a git checkout" }

# 1. Refuse while anything live or unexpected is running.
$procs = @(Get-LcProcs)
$live = @($procs | Where-Object { $_.CommandLine -match '--allow-usb' -or $_.CommandLine -match '\swalkthrough\s' })
if ($live.Count -gt 0) {
  foreach ($p in $live) { Say ("running: PID {0}  {1}" -f $p.Id, $p.CommandLine) }
  Fail 'safety check' 'a live engine (--allow-usb) or a walkthrough is running. Finish or black out that session first; this script will not touch it.'
}
$ours = @($procs | Where-Object { Test-OurSimulator $_ })
$other = @($procs | Where-Object { -not (Test-OurSimulator $_) })
if ($other.Count -gt 0) {
  foreach ($p in $other) { Say ("running: PID {0}  {1}" -f $p.Id, $p.CommandLine) }
  Fail 'safety check' 'other lasercube-control processes are running (they would lock the build). Close them first.'
}
$st = Get-State
if ($st -and $st.allow_usb) { Fail 'safety check' "the engine on port $Port has USB output allowed; this script only restarts the simulator." }

# 2. Pull main, fast-forward only.
$branch = (git -C $Repo rev-parse --abbrev-ref HEAD 2>$null)
if ($branch -ne 'main') { Fail 'git' "checkout is on '$branch', not main" }
$dirty = @(git -C $Repo status --porcelain --untracked-files=no 2>$null)
if ($dirty.Count -gt 0) { Fail 'git' ("uncommitted changes to tracked files:`n  " + ($dirty -join "`n  ")) }
$before = (git -C $Repo rev-parse --short HEAD 2>$null)
Say 'git fetch origin main'
git -C $Repo fetch -q origin main 2>&1 | ForEach-Object { Say "  $_" }
if ($LASTEXITCODE -ne 0) { Fail 'git' 'fetch failed' }
git -C $Repo merge -q --ff-only origin/main 2>&1 | ForEach-Object { Say "  $_" }
if ($LASTEXITCODE -ne 0) { Fail 'git' 'main cannot fast-forward to origin/main (local commits?)' }
$after = (git -C $Repo rev-parse --short HEAD 2>$null)
$summary['Pulled'] = if ($before -eq $after) { "already up to date ($after)" } else { "$before -> $after" }

# 3. Stop the old simulator (Windows locks the exe while it runs). Blackout first.
if ($ours.Count -gt 0) {
  try { Invoke-RestMethod -Method Post -Uri "$base/api/blackout" -ContentType 'application/json' -Body '{}' -TimeoutSec 2 | Out-Null; Say 'blackout sent to the old simulator' } catch { Say 'old simulator did not answer blackout (continuing)' }
  foreach ($p in $ours) { Say "stopping old simulator PID $($p.Id)"; Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Milliseconds 800
}
$summary['Old simulator'] = if ($ours.Count -gt 0) { 'stopped (PID ' + (($ours | ForEach-Object { $_.Id }) -join ', ') + ')' } else { 'none running' }

# 4. Build release, then tests.
$failed = $null
Say 'cargo build --release'
cargo build --release --manifest-path (Join-Path $Repo 'Cargo.toml') 2>&1 | Tee-Object -FilePath (Join-Path $logs 'update-build.txt') | Select-Object -Last 3 | ForEach-Object { Say "  $_" }
if ($LASTEXITCODE -ne 0) { $failed = 'build'; $summary['Build'] = 'FAILED (logs\update-build.txt)' } else { $summary['Build'] = 'ok' }

if (-not $failed) {
  if ($SkipTests) {
    $summary['Tests'] = 'skipped (-SkipTests)'
  } else {
    Say 'cargo test (a few minutes)'
    $t = cargo test --manifest-path (Join-Path $Repo 'Cargo.toml') 2>&1 | Tee-Object -FilePath (Join-Path $logs 'update-tests.txt')
    $code = $LASTEXITCODE
    $results = @($t | Where-Object { $_ -match '^test result:' })
    $passed = 0; $nfail = 0
    foreach ($r in $results) { if ($r -match '(\d+) passed; (\d+) failed') { $passed += [int]$Matches[1]; $nfail += [int]$Matches[2] } }
    if ($code -ne 0) { $failed = 'tests'; $summary['Tests'] = "FAILED: $passed passed, $nfail failed (logs\update-tests.txt)" }
    else { $summary['Tests'] = "ok: $passed passed" }
  }
}

# 5. Restart the simulator (never --allow-usb). The old binary is used if the build failed.
if ($NoRestart) {
  $summary['Simulator'] = 'not restarted (-NoRestart)'
} elseif (-not (Test-Path $exe)) {
  $summary['Simulator'] = "NOT started: $exe missing"
  if (-not $failed) { $failed = 'restart' }
} else {
  $srvArgs = @('serve', '--port', "$Port", '--osc-port', "$OscPort")
  if ($AllowHost) { $srvArgs += @('--allow-host', $AllowHost) }
  $sp = @{ FilePath = $exe; ArgumentList = $srvArgs; WorkingDirectory = $Repo; PassThru = $true;
           RedirectStandardOutput = (Join-Path $logs "serve-$Port-out.txt"); RedirectStandardError = (Join-Path $logs "serve-$Port-log.txt") }
  if ($onWindows) { $sp['WindowStyle'] = 'Hidden' }
  $proc = Start-Process @sp
  Say ("started: {0} {1} (PID {2})" -f $exeName, ($srvArgs -join ' '), $proc.Id)
  $st = $null
  for ($i = 0; $i -lt 30 -and -not $st; $i++) { Start-Sleep -Milliseconds 500; $st = Get-State }
  if (-not $st) {
    $summary['Simulator'] = "NOT answering on $base (logs\serve-$Port-log.txt)"
    if (-not $failed) { $failed = 'restart' }
  } elseif ($st.allow_usb -or $st.output_state -ne 'disarmed') {
    try { Invoke-RestMethod -Method Post -Uri "$base/api/blackout" -ContentType 'application/json' -Body '{}' -TimeoutSec 2 | Out-Null } catch {}
    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    $summary['Simulator'] = "STOPPED: came up with allow_usb=$($st.allow_usb) state=$($st.output_state)"
    $failed = 'restart'
  } else {
    $hostNote = if ($AllowHost) { "allow-host $AllowHost" } else { 'localhost only (no -AllowHost)' }
    $summary['Simulator'] = "running on $base (PID $($proc.Id)), simulator only, DISARMED, $hostNote"
  }
}

if ($failed) { Fail $failed 'see the summary below' }
$summary['RESULT'] = 'OK'
Show-Summary
exit 0
