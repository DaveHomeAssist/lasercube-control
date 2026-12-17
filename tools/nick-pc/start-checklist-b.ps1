# Start button for Nick: launches the LIVE Checklist B walkthrough ONCE.
# Single-use: it works only while Claude has left a one-time arm file (with an expiry time) in place.
# The arm file is deleted the moment the run starts, so the button is disarmed again after one use.
Add-Type -AssemblyName System.Windows.Forms
$script = Join-Path $PSScriptRoot 'gate2-checklist-b.ps1'
$arm = Join-Path $PSScriptRoot 'start-button.armed'
function Say($m) { [void][System.Windows.Forms.MessageBox]::Show($m, 'LaserCube test', 'OK', 'Information') }

$running = Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | Where-Object { $_.CommandLine -match 'gate2-checklist-b\.ps1' -and $_.ProcessId -ne $PID }
if ($running -or (Get-Process lasercube-control -ErrorAction SilentlyContinue)) { Say 'A LaserCube test is already running. Look for its pop-up (it may be behind other windows).'; exit }

$ok = $false
if (Test-Path $arm) {
  try { $exp = [datetime]::Parse((Get-Content $arm -Raw).Trim(), [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::RoundtripKind); $ok = ([datetime]::UtcNow -lt $exp.ToUniversalTime()) } catch { $ok = $false }
}
if (-not $ok) { Remove-Item $arm -ErrorAction SilentlyContinue; Say "This start button is not armed right now.`n`nA live laser test can only be started when Dave has approved it. Ask Dave."; exit }

Remove-Item $arm -Force   # single use: disarm before launching
$ev = "C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\$(Get-Date -Format yyyy-MM-dd-HHmmss)-checklist-b-LIVE-start-button"
Start-Process powershell.exe -WindowStyle Hidden -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$script`"", '-Live', '-Ev', "`"$ev`""

