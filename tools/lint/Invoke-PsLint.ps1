<#
.SYNOPSIS
  Lint every tools/**/*.ps1 for Windows PowerShell 5.1 (T74). Used by CI.
.DESCRIPTION
  1. Parses each script with the running PowerShell's parser (CI runs this step
     under Windows PowerShell 5.1 itself, so 5.1-only parse errors fail).
  2. Runs PSScriptAnalyzer with tools/lint/PSScriptAnalyzerSettings.psd1
     (5.1 syntax, command and type compatibility, plus a few safety rules).
  Exits 1 if anything is found, 0 when clean.
#>
param(
  [string]$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path,
  [switch]$ParseOnly
)
$ErrorActionPreference = 'Stop'
$tools = Join-Path $Root 'tools'
$files = @(Get-ChildItem -Path $tools -Recurse -Filter '*.ps1' -File | Sort-Object FullName)
Write-Output ("PowerShell {0} ({1}), {2} scripts under tools/" -f $PSVersionTable.PSVersion, $PSVersionTable.PSEdition, $files.Count)
$bad = 0

foreach ($f in $files) {
  $tokens = $null; $errs = $null
  [void][System.Management.Automation.Language.Parser]::ParseFile($f.FullName, [ref]$tokens, [ref]$errs)
  foreach ($e in $errs) {
    $bad++
    Write-Output ("PARSE {0}:{1}: {2}" -f $f.FullName.Substring($Root.Length + 1), $e.Extent.StartLineNumber, $e.Message)
  }
}

if (-not $ParseOnly) {
  $settings = Join-Path $PSScriptRoot 'PSScriptAnalyzerSettings.psd1'
  foreach ($f in $files) {
    $found = @(Invoke-ScriptAnalyzer -Path $f.FullName -Settings $settings)
    foreach ($d in $found) {
      $bad++
      Write-Output ("{0} {1}:{2}: {3}" -f $d.RuleName, $f.FullName.Substring($Root.Length + 1), $d.Line, $d.Message)
    }
  }
}

if ($bad -gt 0) {
  Write-Output "FAILED: $bad finding(s)"
  exit 1
}
Write-Output 'OK: no findings'
exit 0
