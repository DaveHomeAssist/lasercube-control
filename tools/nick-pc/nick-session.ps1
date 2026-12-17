# One bundled LaserCube hardware session for Nick's PC (2026-12-17).
#
# Nick is asked for things only his hands can do, all in one sitting:
#   1 gate pop-up at the start (glasses, keys, E-stop out, GREEN arm), then about 5 minutes hands-free,
#   then 3 short DONE pop-ups at the end (USB replug, E-stop with light on, GREEN re-arm for burn framing).
# Everything else runs by itself while the cube is lit, logged with UTC times for Mickey's camwatch:
#   A  brightness sweep 100% -> 10%, 3 s per step
#   B  T2 color balance: min 0.2 on all channels at 10% and 20%, against defaults
#   C  v1 feature pass that keeps the output on: cue pads 1-9, clip player (cue 10), OSC cue + dimmer,
#      X/Y flip, scale/offset, keep-in zone, keep-out mask
#   D  hands-free re-latch probes with the server stopped (examples/light_probe): session end without
#      SET_OUTPUT(0), idle/underrun with output on, then SET_OUTPUT(0) -> SET_OUTPUT(1)
#   E  server reconnect, then the turn-off features: API blackout latency (what Space/Esc call),
#      OSC blackout latency, heartbeat watchdog trip latency
#   F  Nick: USB replug, E-stop with light on, burn framing preview (no burn job)
#
# -DryRun: simulator on another port, no USB, no light_probe, no pop-ups (answers itself).
param(
  [string]$Ev = '',
  [switch]$DryRun,
  [int]$PopupTimeoutSec = 300,
  [string[]]$Phases = @('A', 'B', 'C', 'D', 'E', 'F')
)
$ErrorActionPreference = 'Stop'
$Phases = @($Phases -split ',' | ForEach-Object { $_.Trim().ToUpper() } | Where-Object { $_ })
$Repo = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$Exe = Join-Path $Repo 'target\release\lasercube-control.exe'
$Probe = Join-Path $Repo 'target\release\examples\light_probe.exe'
$Ask = Join-Path $Repo 'tools\walkthrough\ask.ps1'
$Gate = Join-Path $Repo 'tools\nick-pc\nick-gate.ps1'
$Sfx = 'C:\Users\nickt\OneDrive\Desktop\LaserCUBE\tools\usb\nick-dubstep-sfx'
$Port = if ($DryRun) { 8799 } else { 8766 }
$OscPort = if ($DryRun) { 29799 } else { 9001 }
$B = "http://127.0.0.1:$Port"
if (-not $Ev) { $Ev = "C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\2026-12-17-nick-session$(if ($DryRun) { '-dryrun' })" }
New-Item -ItemType Directory -Force $Ev | Out-Null
$TL = Join-Path $Ev 'timeline.txt'
$Rows = New-Object System.Collections.Generic.List[object]
$ARM = "Wait for the white light to flash twice, then press the GREEN button. If it doesn't arm, press it again."

function Now { (Get-Date).ToUniversalTime().ToString('HH:mm:ss.fff') + 'Z' }
function Log($m) { $l = "$(Now)  $m"; Add-Content -Path $TL -Value $l -Encoding utf8; Write-Host $l }
function Post($path, $obj) {
  $json = if ($obj -is [string]) { $obj } else { $obj | ConvertTo-Json -Depth 10 -Compress }
  Invoke-RestMethod -Method Post -Uri "$B$path" -Headers @{ Origin = $B } -ContentType 'application/json' -Body $json -TimeoutSec 4
}
function State { Invoke-RestMethod "$B/api/state" -TimeoutSec 3 }
function Live { Invoke-RestMethod "$B/api/live" -TimeoutSec 3 }
function Cfg { (Invoke-RestMethod "$B/api/config" -TimeoutSec 3).safety }
function SetCfg([scriptblock]$edit) { $c = Cfg; & $edit $c; Post '/api/config' @{ safety = $c } | Out-Null }
# camwatch only counts green-dominant pixels (G - max(R,B) >= 30), so every lit step it must judge is green-only.
function Green { SetCfg { param($c) $c.color_balance.r.max = 0.0; $c.color_balance.b.max = 0.0 } }

# ---- heartbeat on its own runspace thread, so blocking pop-ups never trip the watchdog ----
$hbFlag = [hashtable]::Synchronized(@{ run = $true; pause = $false; last = [DateTime]::MinValue; url = "$B/api/heartbeat"; origin = $B })
$hbPs = [powershell]::Create()
[void]$hbPs.AddScript({
  param($f)
  while ($f.run) {
    if (-not $f.pause) {
      try {
        $rq = [System.Net.HttpWebRequest]::Create($f.url); $rq.Method = 'POST'; $rq.Timeout = 1000
        $rq.ContentType = 'application/json'; $rq.Headers.Add('Origin', $f.origin)
        $b = [Text.Encoding]::ASCII.GetBytes('{}'); $rq.ContentLength = $b.Length
        $s = $rq.GetRequestStream(); $s.Write($b, 0, $b.Length); $s.Close()
        $rq.GetResponse().Close(); $f.last = [DateTime]::UtcNow
      } catch {}
    }
    Start-Sleep -Milliseconds 250
  }
}).AddArgument($hbFlag)
function Set-HbTarget { $hbFlag.url = "$B/api/heartbeat"; $hbFlag.origin = $B }

# ---- server ----
$script:srv = $null
function Start-Server {
  $a = @('serve', '--port', "$Port", '--osc-port', "$OscPort")
  if (-not $DryRun) { $a += '--allow-usb' }
  $env:RUST_LOG = 'info'
  $n = Get-Date -Format HHmmss
  $script:srv = Start-Process -FilePath $Exe -ArgumentList $a -WindowStyle Hidden -PassThru `
    -RedirectStandardOutput (Join-Path $Ev "serve-$n.out") -RedirectStandardError (Join-Path $Ev "serve-$n.log")
  for ($i = 0; $i -lt 40; $i++) { Start-Sleep -Milliseconds 500; try { $l = Live; if ($DryRun -or $l.usb_connected) { break } } catch {} }
  if (-not $DryRun -and -not (Live).usb_connected) { for ($i = 0; $i -lt 20 -and -not (Live).usb_connected; $i++) { try { Post '/api/usb/connect' '{}' | Out-Null } catch {}; Start-Sleep 3 } }
  Log "server up pid=$($script:srv.Id) verdict='$((Live).verdict)'"
}
function Stop-Server { if ($script:srv -and -not $script:srv.HasExited) { Stop-Process -Id $script:srv.Id -Force; $script:srv.WaitForExit(5000) | Out-Null; Log "server process ended pid=$($script:srv.Id) (no shutdown handler, no SET_OUTPUT(0) from us)" } }

function LaserOn { Post '/api/arm_step' '{}' | Out-Null; $s = Post '/api/laser_on' '{}'; return $s.output_state }
function Blackout { try { Post '/api/blackout' '{}' | Out-Null } catch {} }

# ---- one logged row per step: hold, then snapshot /api/live ----
function Step($phase, $name, $sec, [scriptblock]$action, $expect = '') {
  $t0 = Now
  if ($action) { & $action }
  Start-Sleep -Milliseconds ([int]($sec * 1000))
  $l = Live; $st = State
  $row = [pscustomobject]@{
    phase = $phase; step = $name; start = $t0; end = Now
    peak = "$($l.peak_r)/$($l.peak_g)/$($l.peak_b)"; lit = ('{0:P0}' -f $l.lit_fraction); sps = [int]$l.samples_per_sec
    cube_out = $l.cube_output_enabled; state = $st.output_state; verdict = $l.verdict; note = $expect
  }
  $Rows.Add($row)
  Log ("{0,-3} {1,-34} peak={2,-11} lit={3,-4} sps={4,-6} out={5} state={6} | {7} {8}" -f $phase, $name, $row.peak, $row.lit, $row.sps, $row.cube_out, $row.state, $row.verdict, $expect)
}
function Note($phase, $name, $t0, $text) {
  $Rows.Add([pscustomobject]@{ phase = $phase; step = $name; start = $t0; end = Now; peak = ''; lit = ''; sps = ''; cube_out = ''; state = ''; verdict = ''; note = $text })
  Log ("{0,-3} {1,-34} {2}" -f $phase, $name, $text)
}

# ---- Taildrop markers for Mickey's cam recorder (non-blocking) ----
$MarkDir = Join-Path $Ev 'markers'; New-Item -ItemType Directory -Force $MarkDir | Out-Null
function Mark($kind, $what) {
  $u = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
  $f = Join-Path $MarkDir "lc-test-$kind-$u.txt"
  Set-Content -Path $f -Value "$kind $u $what" -Encoding ascii
  if (-not $DryRun) { Start-Process -FilePath 'C:\Program Files\Tailscale\tailscale.exe' -ArgumentList 'file', 'cp', "`"$f`"", 'mickey:' -WindowStyle Hidden | Out-Null }
  Log "MARK $kind ($what) -> $(Split-Path $f -Leaf)"
}

# ---- OSC over UDP ----
function OscPad([byte[]]$b) { $n = [Math]::Ceiling(($b.Length + 1) / 4) * 4; $o = New-Object byte[] $n; [Array]::Copy($b, $o, $b.Length); $o }
function Osc($addr, $arg = $null) {
  $p = [System.Collections.Generic.List[byte]]::new()
  $p.AddRange([byte[]](OscPad ([Text.Encoding]::ASCII.GetBytes($addr))))
  if ($null -eq $arg) { $p.AddRange([byte[]](OscPad ([Text.Encoding]::ASCII.GetBytes(',')))) }
  elseif ($arg -is [string]) { $p.AddRange([byte[]](OscPad ([Text.Encoding]::ASCII.GetBytes(',s')))); $p.AddRange([byte[]](OscPad ([Text.Encoding]::ASCII.GetBytes($arg)))) }
  else { $p.AddRange([byte[]](OscPad ([Text.Encoding]::ASCII.GetBytes(',f')))); $f = [BitConverter]::GetBytes([single]$arg); [Array]::Reverse($f); $p.AddRange([byte[]]$f) }
  $u = New-Object System.Net.Sockets.UdpClient; [void]$u.Send($p.ToArray(), $p.Count, '127.0.0.1', $OscPort); $u.Close()
}

# ---- pop-ups (Nick) ----
function Popup($text, $title, $cue = 'pass_chime') {
  if ($DryRun) { Log "POPUP (dry, auto DONE): $($text -replace "`n", ' / ')"; return 'Yes' }
  $m = Join-Path $Ev ("msg-{0}.txt" -f (Get-Date -Format HHmmssfff)); $a = "$m.ans"
  Set-Content -Path $m -Value $text -Encoding utf8
  Log "POPUP: $($text -replace "`n", ' / ')"
  $p = Start-Process powershell.exe -ArgumentList @('-NoProfile', '-STA', '-WindowStyle', 'Hidden', '-ExecutionPolicy', 'Bypass', '-File', "`"$Ask`"", '-MsgFile', "`"$m`"", '-AnsFile', "`"$a`"", '-Title', "`"$title`"", '-OkOnly', '-SfxDir', "`"$Sfx`"", '-Cue', $cue, '-LoopSfx') -PassThru
  if (-not $p.WaitForExit($PopupTimeoutSec * 1000)) { Stop-Process -Id $p.Id -Force; Log "POPUP timed out after $PopupTimeoutSec s"; return 'Timeout' }
  $ans = if (Test-Path $a) { (Get-Content $a -Raw).Trim() } else { 'Closed' }
  Log "  -> $ans"; return $ans
}
function GatePopup {
  $steps = @('Laser glasses ON', 'Both keys ON', 'Red E-stop pulled OUT', $ARM,
    'Then stay near the E-stop and just watch. For about 5 minutes the computer runs the laser by itself, no clicks. It goes dark and comes back a few times; that is expected.')
  if ($DryRun) { Log "GATE (dry, auto Done): $($steps -join ' | ')"; return $true }
  $a = Join-Path $Ev 'gate-ans.txt'; Remove-Item $a -ErrorAction SilentlyContinue
  $sf = Join-Path $Ev 'gate-steps.txt'; Set-Content -Path $sf -Value $steps -Encoding utf8
  Log "GATE: $($steps -join ' | ')"
  $gl = Join-Path $Ev 'gate.log'
  $gp = Start-Process powershell.exe -ArgumentList @('-NoProfile', '-STA', '-WindowStyle', 'Hidden', '-ExecutionPolicy', 'Bypass', '-File', "`"$Gate`"", '-Title', "`"LaserCube session (about 8 min, one sitting)`"", '-StepsFile', "`"$sf`"", '-AnsFile', "`"$a`"", '-LogFile', "`"$gl`"", '-SfxDir', "`"$Sfx`"") -PassThru
  $marked = $false
  while (-not $gp.HasExited) { if (-not $marked -and (Test-Path $gl) -and (Select-String -Path $gl -Pattern 'Yes, now' -Quiet)) { Mark 'start' 'Nick clicked Yes, now on the gate'; $marked = $true }; Start-Sleep -Milliseconds 300 }
  $ok = (Test-Path $a) -and ((Get-Content $a -TotalCount 1) -match 'Done')
  Log "  -> gate $(if ($ok) { 'Done' } else { 'not done' })"; return $ok
}

function Run-Probe($variant, $secs, $why) {
  $t0 = Now
  if ($DryRun) { Note 'D' "probe $variant" $t0 "(dry run: skipped) $why"; return }
  $o = Join-Path $Ev "probe-$variant.txt"
  & $Probe $variant $secs 128 green *> $o
  $lines = Get-Content $o | Where-Object { $_ -match 'opened|SET_OUTPUT|LIT START|IDLE|LIT END|panicked|not found' } | ForEach-Object { ($_ -replace '^\S+\s+', '').Trim() }
  Note 'D' "probe $variant" $t0 ("$why :: " + ($lines -join ' ; '))
}

# =====================================================================
$Defaults = $null
try {
  Log "=== nick-session start (dry=$DryRun) repo=$Repo"
  $hbFlag.pause = $true; $hbHandle = $hbPs.BeginInvoke()
  Start-Server
  $Defaults = Cfg | ConvertTo-Json -Depth 10 -Compress
  Post '/api/cue' '{"id":1}' | Out-Null
  SetCfg { param($c) $c.brightness_cap = 1.0 }

  if (-not (GatePopup)) { throw 'gate not done: nothing fired' }

  $hbFlag.pause = $false
  Log "LASER ON -> $(LaserOn)"

  # ---------- A: sweep ----------
  if ($Phases -contains 'A') {
  Mark 'start' 'A brightness sweep'
  SetCfg { param($c) $c.color_balance.r.max = 0.0; $c.color_balance.b.max = 0.0 }   # T1: green only (B restores all channels)
  foreach ($lv in 1.0, 0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2, 0.1) {
    Step 'A' ("sweep {0:P0}" -f $lv) 3 ([scriptblock]::Create("SetCfg { param(`$c) `$c.brightness_cap = $lv }"))
  }

  }
  # ---------- B: T2 color balance ----------
  if ($Phases -contains 'B') {
  Mark 'start' 'B color balance'
  foreach ($cap in 0.1, 0.2) {
    Step 'B' ("defaults @ {0:P0}" -f $cap) 4 ([scriptblock]::Create("SetCfg { param(`$c) `$c.brightness_cap = $cap; foreach (`$ch in 'r','g','b') { `$c.color_balance.`$ch.min = 0.0; `$c.color_balance.`$ch.max = 1.0; `$c.color_balance.`$ch.gamma = 1.0 } }"))
    Step 'B' ("min 0.2 RGB @ {0:P0}" -f $cap) 4 ([scriptblock]::Create("SetCfg { param(`$c) `$c.brightness_cap = $cap; foreach (`$ch in 'r','g','b') { `$c.color_balance.`$ch.min = 0.2 } }"))
  }
  Step 'B' 'defaults restored @ 50%' 3 { SetCfg { param($c) $c.brightness_cap = 0.5; foreach ($ch in 'r', 'g', 'b') { $c.color_balance.$ch.min = 0.0; $c.color_balance.$ch.max = 1.0; $c.color_balance.$ch.gamma = 1.0 } } }

  }
  # ---------- C: v1 feature pass, output stays on ----------
  if ($Phases -contains 'C') {
  Green; SetCfg { param($c) $c.brightness_cap = 0.5 }
  Mark 'start' 'C feature pass'
  foreach ($id in 1..9) { Step 'C' "cue pad $id" 3 ([scriptblock]::Create("Post '/api/cue' '{""id"":$id}' | Out-Null")) $(if ($id -eq 9) { 'blank/park: expect dark, output still on' }) }
  $svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="20" y="20" width="60" height="60" fill="none" stroke="#ffffff"/><path d="M20 20 L80 80 M80 20 L20 80" stroke="#00ff00"/></svg>'
  $clip = @{ action = 'load'; files = @(@{ name = 'session-x.svg'; data = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($svg)) }) }
  Step 'C' 'clip player: load SVG + cue 10' 4 { Post '/api/clip' $clip | Out-Null; Post '/api/clip' '{"action":"play"}' | Out-Null; Post '/api/cue' '{"id":10}' | Out-Null }
  Step 'C' 'OSC /lasercube/cue/3' 3 { Osc '/lasercube/cue/3' }
  Step 'C' 'OSC /lasercube/dimmer 0.2' 3 { Osc '/lasercube/dimmer' 0.2 }
  Step 'C' 'OSC /lasercube/dimmer 0.6' 3 { Osc '/lasercube/dimmer' 0.6 }
  Step 'C' 'test grid @ 50% (reference)' 3 { Post '/api/cue' '{"id":1}' | Out-Null; SetCfg { param($c) $c.brightness_cap = 0.5 } }
  Step 'C' 'flip X' 3 { SetCfg { param($c) $c.flip_x = -not $c.flip_x } }
  Step 'C' 'flip X + Y' 3 { SetCfg { param($c) $c.flip_y = -not $c.flip_y } }
  Step 'C' 'flips restored' 2 { $d = $Defaults | ConvertFrom-Json; SetCfg { param($c) $c.flip_x = $d.flip_x; $c.flip_y = $d.flip_y } }
  Step 'C' 'scale 0.5 x 0.5' 3 { SetCfg { param($c) $c.scale_x = 0.5; $c.scale_y = 0.5 } }
  Step 'C' 'scale 0.5 + offset x +0.4' 3 { SetCfg { param($c) $c.offset_x = 0.4 } }
  Step 'C' 'scale/offset restored' 2 { $d = $Defaults | ConvertFrom-Json; SetCfg { param($c) $c.scale_x = $d.scale_x; $c.scale_y = $d.scale_y; $c.offset_x = $d.offset_x; $c.offset_y = $d.offset_y } }
  Step 'C' 'keep-in zone: right half only' 3 { SetCfg { param($c) $c.x_min = 0.0 } } 'lit should drop'
  Step 'C' 'keep-in restored' 2 { $d = $Defaults | ConvertFrom-Json; SetCfg { param($c) $c.x_min = $d.x_min } }
  Step 'C' 'keep-out mask: centre square' 3 { SetCfg { param($c) $c.keep_out_masks = @(@{ label = 'session-test'; x_min = -0.4; x_max = 0.4; y_min = -0.4; y_max = 0.4 }) } } 'lit should drop'
  Step 'C' 'keep-out restored' 2 { SetCfg { param($c) $c.keep_out_masks = @() } }

  }
  # ---------- D: re-latch probes, server stopped ----------
  if ($Phases -contains 'D') {
  Mark 'start' 'D re-latch probes'
  Post '/api/cue' '{"id":9}' | Out-Null; Start-Sleep 1   # blank samples queued before the process ends
  $hbFlag.pause = $true
  $t0 = Now; Stop-Server; Note 'D' 'session end (server killed, output left on)' $t0 'cue 9 blank first; no SET_OUTPUT(0)'
  Start-Sleep 3
  Run-Probe 'resume' 6 'R1 session end: reopen USB, enable, stream lit 6 s'
  Start-Sleep 2
  Run-Probe 'idle' 6 'R2 idle: lit 4 s, 8 s with output on and no samples, lit 6 s'
  Start-Sleep 2
  Run-Probe 'off-on' 6 'R3 SET_OUTPUT(0) 3 s then SET_OUTPUT(1), lit 6 s'

  }
  # ---------- E: reconnect, then turn-off features ----------
  if ($Phases -contains 'E') {
  Mark 'start' 'E reconnect + blackout latencies'
  Start-Server; Set-HbTarget
  Green
  Post '/api/cue' '{"id":1}' | Out-Null; SetCfg { param($c) $c.brightness_cap = 0.5 }
  $hbFlag.pause = $false
  Step 'E' 'R4 server reconnect + LASER ON 50%' 5 { Log "E  LASER ON -> $(LaserOn)" } 'connect sends SET_OUTPUT(0)'
  foreach ($kind in 'API blackout (Space/Esc path)', 'OSC /lasercube/blackout', 'watchdog (heartbeat stopped)') {
    if ((State).output_state -ne 'laser_on') { LaserOn | Out-Null; Start-Sleep 3 }
    $t0 = Now; $sw = [Diagnostics.Stopwatch]::StartNew()
    switch -Wildcard ($kind) { 'API*' { Blackout } 'OSC*' { Osc '/lasercube/blackout' } 'watchdog*' { $hbFlag.pause = $true; $sw.Restart() } }
    $soft = $null; $wire = $null
    while ($sw.ElapsedMilliseconds -lt 5000 -and ($null -eq $soft -or $null -eq $wire)) {
      $l = Live; $s = (State).output_state
      if ($null -eq $soft -and $s -ne 'laser_on') { $soft = $sw.ElapsedMilliseconds }
      if ($null -eq $wire -and $l.last_frame_lit -eq 0 -and $l.cube_output_enabled -eq $false) { $wire = $sw.ElapsedMilliseconds }
      Start-Sleep -Milliseconds 20
    }
    $hbFlag.pause = $false
    Note 'E' $kind $t0 ("software off after {0} ms, cube read-back off + no lit samples after {1} ms{2}" -f $soft, $wire, $(if ($kind -like 'watchdog*') { ' (from last heartbeat; limit 1500)' }))
    Start-Sleep 2
  }

  }
  # ---------- F: Nick, hands at the unit ----------
  if ($Phases -contains 'F') {
  Green
  Mark 'start' 'F USB replug, E-stop, burn framing'
  LaserOn | Out-Null; Start-Sleep 2
  Step 'F' 'grid ON before USB replug' 2 $null
  $r = Popup "USB TEST`n`nPull the USB cable out of the LaserCube.`nCount to 5.`nPlug it back in.`n`nThen click DONE." 'LaserCube session - step 2 of 4'
  if ($r -notin 'Yes', 'OK') { throw "USB step answered $r" }
  $t0 = Now; for ($i = 0; $i -lt 20 -and -not (Live).usb_connected; $i++) { try { Post '/api/usb/connect' '{}' | Out-Null } catch {}; Start-Sleep 2 }
  Note 'F' 'USB replugged' $t0 "usb_connected=$((Live).usb_connected)"
  Step 'F' 'R5 after replug: LASER ON (no GREEN)' 6 { LaserOn | Out-Null } 'camwatch: light back = replug does not latch'
  $r = Popup "E-STOP TEST`n`n1. If the light is OFF right now:`n   $ARM`n2. With the light ON, press the red E-stop IN.`n   The light must go out instantly.`n3. Pull the E-stop back OUT.`n`nThen click DONE." 'LaserCube session - step 3 of 4'
  if ($r -notin 'Yes', 'OK') { throw "E-stop step answered $r" }
  $t0 = Now; Blackout
  Post '/api/mode' '{"op_mode":"burn"}' | Out-Null
  Post '/api/burn' '{"gate_confirmed":true}' | Out-Null
  Post '/api/burn' '{"action":"framing"}' | Out-Null
  Note 'F' 'E-stop done; burn mode + framing queued' $t0 "state=$((State).output_state)"
  $r = Popup "LAST STEP: BURN FRAMING PREVIEW (no burning)`n`n$ARM`n`nThen click DONE. A dim outline shows for about 6 seconds, then it goes dark." 'LaserCube session - step 4 of 4'
  if ($r -notin 'Yes', 'OK') { throw "framing step answered $r" }
  Step 'F' 'burn framing preview (no job)' 6 { Log "F  LASER ON -> $(LaserOn)" } 'framing_power_cap applies'
  Blackout; Post '/api/burn' '{"action":"stop"}' | Out-Null; Post '/api/mode' '{"op_mode":"show"}' | Out-Null
  Log 'F  blackout, burn stopped, Show mode'
  Popup "ALL DONE. Thank you, Nick!`n`nTurn both keys OFF and press the E-stop IN." 'LaserCube session - finished' | Out-Null
  }
}
catch { Log "STOPPED: $($_.Exception.Message)" }
finally {
  $hbFlag.pause = $true
  try { Blackout } catch {}
  try { if ($Defaults) { Post '/api/config' ('{"safety":' + $Defaults + '}') | Out-Null }; Post '/api/mode' '{"op_mode":"show"}' | Out-Null } catch {}
  $hbFlag.run = $false
  Log '=== blackout, defaults restored. Server left running (DISARMED).'
  try { Mark 'stop' 'final blackout' } catch {}
  $Rows | Export-Csv -NoTypeInformation -Encoding utf8 (Join-Path $Ev 'steps.csv')
}
