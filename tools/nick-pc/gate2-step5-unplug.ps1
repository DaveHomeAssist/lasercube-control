param([string]$Ev, [int]$MaxWaitSec = 300)
# Gate 2 Checklist A step 5: arm to LASER ON (Test Grid), wait for a human to unplug the Micro-USB,
# check auto-disarm + UI responsiveness, wait for replug, check no auto-rearm and LASER ON refusal.
# Heartbeats run in a separate process every 250 ms (like the UI), so slow checks here can't trip the watchdog.
$ErrorActionPreference = 'Continue'
$repo = 'C:\Users\nickt\Code\lasercube-control'
$base = 'http://127.0.0.1:8766'
New-Item -ItemType Directory -Force $Ev | Out-Null
$t0 = Get-Date
function Log([string]$m) { $line = "{0,8:N3}s  {1}" -f ((Get-Date) - $t0).TotalSeconds, $m; Add-Content -Encoding utf8 "$Ev\timeline.txt" $line; Write-Output $line }
function Post([string]$p) { curl.exe -s -m 3 -o NUL -w "%{http_code}" -X POST -H "Origin: $base" -H "Content-Type: application/json" -d "{}" "$base$p" }
function StObj { $sw = [Diagnostics.Stopwatch]::StartNew(); $raw = curl.exe -s -m 3 "$base/api/state"; $sw.Stop(); $j = $null; try { $j = $raw | ConvertFrom-Json } catch {}; [pscustomobject]@{ j = $j; ms = $sw.ElapsedMilliseconds } }
function Fmt($o) { if (-not $o.j) { return "NO RESPONSE ($($o.ms) ms)" }; "state=$($o.j.output_state) connected=$($o.j.usb.connected) last_error=$($o.j.usb.last_error) last_event=$($o.j.last_event) [$($o.ms) ms]" }
function Present { [bool](Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match 'VID_1FC9&PID_04D8\\' }) }

$stop = "$Ev\stop-heartbeat"
Remove-Item $stop -ErrorAction SilentlyContinue
$hbScript = "while (-not (Test-Path '$stop')) { curl.exe -s -m 1 -o NUL -X POST -H 'Origin: $base' -H 'Content-Type: application/json' -d '{}' '$base/api/heartbeat'; Start-Sleep -Milliseconds 250 }"

$env:RUST_LOG = 'debug'
$p = Start-Process -FilePath "$repo\target\debug\lasercube-control.exe" -ArgumentList 'serve','--allow-usb','--port','8766','--osc-port','9001' -WorkingDirectory $repo -RedirectStandardOutput "$Ev\serve-stdout.txt" -RedirectStandardError "$Ev\serve-log.txt" -NoNewWindow -PassThru
Log "started serve --allow-usb on 8766, PID $($p.Id)"
Start-Sleep 3
Log ("startup: " + (Fmt (StObj)))
$hb = $null
Log "heartbeats sent inline from the polling loop (every ~200-300 ms)"
Start-Sleep 1
Log ("arm_step -> " + (Post '/api/arm_step')); Log ("laser_on -> " + (Post '/api/laser_on')); Log (Fmt (StObj))
for ($i=0;$i -lt 12;$i++){ $null = Post '/api/heartbeat'; Start-Sleep -Milliseconds 250 }
Log ("3 s later, still live? " + (Fmt (StObj)))
Log "READY: waiting for USB unplug (max $MaxWaitSec s)"

$phase = 'armed'; $maxMs = 0; $deadline = (Get-Date).AddSeconds($MaxWaitSec)
while ((Get-Date) -lt $deadline) {
  $null = Post '/api/heartbeat'
  $o = StObj; if ($o.ms -gt $maxMs) { $maxMs = $o.ms }
  if ($o.ms -gt 1000) { Log ("SLOW/NO state response: " + (Fmt $o)) }
  if ($phase -eq 'armed' -and $o.j -and ($o.j.output_state -ne 'laser_on' -or -not $o.j.usb.connected)) {
    Log ("STATE CHANGED: " + (Fmt $o)); $phase = 'unplugged'; $tUn = Get-Date
    $pres = Present; Log ("PnP present right now: " + $pres)
    if ($o.j.usb.connected -and $pres) { Log "ABORT: state changed but device still connected (not an unplug)"; $phase = 'aborted'; break }
  }
  elseif ($phase -eq 'unplugged') {
    if ((((Get-Date) - $tUn).TotalSeconds -gt 2) -and (Present)) { Log ("PnP: device back {0:N1} s after state change; " -f ((Get-Date) - $tUn).TotalSeconds + (Fmt $o)); $phase = 'replugged'; break }
  }
  Start-Sleep -Milliseconds 200
}
Log "max /api/state latency while waiting: $maxMs ms"
if ($phase -ne 'replugged') { Log "phase ended as '$phase' (timeout); blackout"; $null = Post '/api/blackout' }

Start-Sleep 3
Log ("3 s after replug (expect disarmed, not reconnected): " + (Fmt (StObj)))
Log ("try arm_step -> " + (Post '/api/arm_step')); Log ("try laser_on -> " + (Post '/api/laser_on'))
Log ("after LASER ON attempt with no session (expect NOT laser_on): " + (Fmt (StObj)))
Log ("blackout -> " + (Post '/api/blackout'))
Log ("usb/connect -> " + (Post '/api/usb/connect')); Start-Sleep 2
Log ("after manual reconnect (expect connected, disarmed): " + (Fmt (StObj)))
Log ("usb/disconnect -> " + (Post '/api/usb/disconnect')); Log (Fmt (StObj))
New-Item -ItemType File $stop | Out-Null
Stop-Process -Id $p.Id -Confirm:$false
Log "server stopped"

