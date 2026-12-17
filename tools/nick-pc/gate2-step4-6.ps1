param([string]$Ev)
$ErrorActionPreference = 'Continue'
$repo = 'C:\Users\nickt\Code\lasercube-control'
$base = 'http://127.0.0.1:8766'
New-Item -ItemType Directory -Force $Ev | Out-Null
$t0 = Get-Date
$events = New-Object System.Collections.Generic.List[string]
function Log([string]$m) { $line = "{0,8:N3}s  {1}" -f ((Get-Date) - $t0).TotalSeconds, $m; $events.Add($line); Write-Output $line }
function Post([string]$p) { curl.exe -s -o NUL -w "%{http_code}" -X POST -H "Origin: $base" -H "Content-Type: application/json" -d "{}" "$base$p" }
function St { $j = curl.exe -s "$base/api/state" | ConvertFrom-Json; "state=$($j.output_state) armed=$($j.armed) connected=$($j.usb.connected) pattern=$($j.pattern) cap=$($j.safety.brightness_cap) pps=$($j.pps) last_error=$($j.usb.last_error) last_event=$($j.last_event)" }

$env:RUST_LOG = 'debug'
$p = Start-Process -FilePath "$repo\target\debug\lasercube-control.exe" -ArgumentList 'serve','--allow-usb','--port','8766','--osc-port','9001' -WorkingDirectory $repo -RedirectStandardOutput "$Ev\serve-stdout.txt" -RedirectStandardError "$Ev\serve-log.txt" -NoNewWindow -PassThru
Log "started serve --allow-usb on 8766, PID $($p.Id)"
Start-Sleep 3
Log ("startup: " + (St))

# ---- Step 4: ARM -> LASER ON (Test Grid, cap 10%) -> DISARM ----
Log ("POST /api/arm_step -> " + (Post '/api/arm_step')); Log (St)
Log ("POST /api/laser_on -> " + (Post '/api/laser_on')); Log (St)
for ($i = 0; $i -lt 12; $i++) { $null = Post '/api/heartbeat'; Start-Sleep -Milliseconds 250 }
Log ("after 3 s live with heartbeats: " + (St))
Log ("POST /api/disarm -> " + (Post '/api/disarm')); Log ("after disarm: " + (St))
Start-Sleep 1
Log ("1 s after disarm: " + (St))

# ---- Step 6: watchdog (stop heartbeats while live) ----
Log ("POST /api/arm_step -> " + (Post '/api/arm_step'))
Log ("POST /api/laser_on -> " + (Post '/api/laser_on')); Log (St)
for ($i = 0; $i -lt 8; $i++) { $null = Post '/api/heartbeat'; Start-Sleep -Milliseconds 250 }
$hb = Get-Date; Log ("last heartbeat sent; now stopping heartbeats. " + (St))
$tripped = $null
while (((Get-Date) - $hb).TotalMilliseconds -lt 4000) {
  $j = curl.exe -s "$base/api/state" | ConvertFrom-Json
  if ($j.output_state -eq 'disarmed') { $tripped = ((Get-Date) - $hb).TotalMilliseconds; break }
  Start-Sleep -Milliseconds 100
}
if ($tripped) { Log ("watchdog disarmed {0:N0} ms after last heartbeat" -f $tripped) } else { Log 'WATCHDOG DID NOT DISARM WITHIN 4 s -> forcing blackout'; $null = Post '/api/blackout' }
Log ("after watchdog: " + (St))

# ---- Clean shutdown ----
Log ("POST /api/usb/disconnect -> " + (Post '/api/usb/disconnect')); Log (St)
Stop-Process -Id $p.Id -Confirm:$false
Start-Sleep 2
Log "server stopped"
$events | Set-Content -Encoding utf8 "$Ev\timeline.txt"
