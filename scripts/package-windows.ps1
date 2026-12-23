<#
.SYNOPSIS
  Package the native Windows app: a portable zip and a per-user Inno Setup installer.

.DESCRIPTION
  Produces, in -OutDir:
    <Artifact>\                      staged folder (also the zip's top folder)
      Laser Live.exe          the native window + tray shell (copy of lasercube-shell.exe)
      lasercube-control.exe          the engine; the shell finds it next to itself
      Launch Laser Live.cmd   starts Laser Live.exe (same as double-click)
      PAUSE.json              the repo's hardware lock file as committed; USB mode needs it
      README.md, STATUS.md, THIRD-PARTY-NOTICES, walkthrough\, nick-pc\ (if present)
    <Artifact>.zip                   portable zip
    <Artifact>-setup.exe             per-user installer (packaging\windows\lasercube-control.iss)

  Live USB: Source > Hardware USB in the window, or from a terminal:
    lasercube-control.exe serve --allow-usb --port 8766

  Optional code signing: set WINDOWS_SIGN_CMD to a PowerShell command line that
  signs one file. "{file}" in it is replaced by the single-quoted path; without
  "{file}" the quoted path is appended. It runs on lasercube-control.exe and
  Laser Live.exe before zipping, then on the setup .exe. A nonzero exit
  fails the build. Empty or unset = unsigned (the default). Example:
    $env:WINDOWS_SIGN_CMD = 'signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /a {file}'

.EXAMPLE
  ./scripts/package-windows.ps1 -Version 1.6.0 `
    -EngineBin target/release/lasercube-control.exe `
    -ShellBin shell/target/release/lasercube-shell.exe `
    -OutDir dist -Artifact laser-live-windows-x64
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$Version,
  [Parameter(Mandatory = $true)][string]$EngineBin,
  [Parameter(Mandatory = $true)][string]$ShellBin,
  [Parameter(Mandatory = $true)][string]$OutDir,
  [Parameter(Mandatory = $true)][string]$Artifact
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repoRoot = Split-Path -Parent $PSScriptRoot
$issPath = Join-Path $repoRoot 'packaging/windows/lasercube-control.iss'

foreach ($f in @($EngineBin, $ShellBin, $issPath)) {
  if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { throw "Missing $f" }
}

function Invoke-SignFile {
  param([Parameter(Mandatory = $true)][string]$Path)
  $template = $env:WINDOWS_SIGN_CMD
  if ([string]::IsNullOrWhiteSpace($template)) { return }
  $quoted = "'" + ($Path -replace "'", "''") + "'"
  if ($template.Contains('{file}')) {
    $commandLine = $template.Replace('{file}', $quoted)
  } else {
    $commandLine = "$template $quoted"
  }
  Write-Host "== Signing $Path"
  $global:LASTEXITCODE = 0
  Invoke-Expression $commandLine
  if ($LASTEXITCODE -ne 0) { throw "WINDOWS_SIGN_CMD failed ($LASTEXITCODE) for $Path" }
}

function Find-Iscc {
  $candidates = @()
  if (${env:ProgramFiles(x86)}) { $candidates += (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe') }
  if ($env:ProgramFiles) { $candidates += (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe') }
  if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe') }
  foreach ($c in $candidates) {
    if (Test-Path -LiteralPath $c -PathType Leaf) { return $c }
  }
  $cmd = Get-Command iscc.exe -ErrorAction SilentlyContinue
  if ($cmd) { return $cmd.Source }
  return $null
}

# Numeric x.y.z.w for VersionInfoVersion (AppVersion may carry a -suffix).
$numeric = '0.0.0.0'
if ($Version -match '^(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:\.(\d+))?') {
  $parts = @()
  for ($i = 1; $i -le 4; $i++) {
    if ($Matches[$i]) { $parts += $Matches[$i] } else { $parts += '0' }
  }
  $numeric = $parts -join '.'
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path
$stage = Join-Path $OutDir $Artifact
$zip = Join-Path $OutDir "$Artifact.zip"
$setupBase = "$Artifact-setup"
$setup = Join-Path $OutDir "$setupBase.exe"

foreach ($p in @($stage, $zip, $setup)) {
  if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Recurse -Force }
}

Write-Host "== Staging $stage (version $Version, file version $numeric)"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item -LiteralPath $EngineBin -Destination (Join-Path $stage 'lasercube-control.exe')
Copy-Item -LiteralPath $ShellBin -Destination (Join-Path $stage 'Laser Live.exe')
foreach ($doc in @('README.md', 'STATUS.md', 'THIRD-PARTY-NOTICES', 'PAUSE.json')) {
  Copy-Item -LiteralPath (Join-Path $repoRoot $doc) -Destination $stage
}
Copy-Item -LiteralPath (Join-Path $repoRoot 'tools/walkthrough') -Destination (Join-Path $stage 'walkthrough') -Recurse
$nickPc = Join-Path $repoRoot 'tools/nick-pc'
if (Test-Path -LiteralPath $nickPc) {
  Copy-Item -LiteralPath $nickPc -Destination (Join-Path $stage 'nick-pc') -Recurse
}

# Same as double-clicking Laser Live.exe (simulator, DISARMED).
$launcher = @"
@echo off
rem Starts the Laser Live window (simulator mode, DISARMED).
rem For live USB hardware use Source, Hardware USB in the window, or run in a terminal:
rem   lasercube-control.exe serve --allow-usb --port 8766
start "" "%~dp0Laser Live.exe" %*
"@
Set-Content -LiteralPath (Join-Path $stage 'Launch Laser Live.cmd') -Value $launcher -Encoding ASCII

Invoke-SignFile -Path (Join-Path $stage 'lasercube-control.exe')
Invoke-SignFile -Path (Join-Path $stage 'Laser Live.exe')

Write-Host "== Building $zip"
Compress-Archive -Path $stage -DestinationPath $zip -Force

Write-Host '== Building installer'
$iscc = Find-Iscc
if (-not $iscc) {
  Write-Host 'ISCC.exe not found; installing Inno Setup via Chocolatey'
  choco install innosetup -y --no-progress
  if ($LASTEXITCODE -ne 0) { throw "choco install innosetup failed ($LASTEXITCODE)" }
  $iscc = Find-Iscc
  if (-not $iscc) { throw 'ISCC.exe still not found after installing Inno Setup' }
}
Write-Host "Using $iscc"

& $iscc `
  "/DAppVersion=$Version" `
  "/DAppVersionNumeric=$numeric" `
  "/DSourceDir=$stage" `
  "/DOutputDir=$OutDir" `
  "/DOutputBaseName=$setupBase" `
  $issPath
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }
if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw "Installer not produced: $setup" }

Invoke-SignFile -Path $setup

Write-Host '== Done'
Get-Item -LiteralPath $zip, $setup | Format-Table Name, Length -AutoSize
