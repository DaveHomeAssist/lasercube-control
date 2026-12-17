param(
  [string]$Ev = "C:\Users\nickt\OneDrive\Desktop\LaserCUBE\verification\$(Get-Date -Format yyyy-MM-dd)-checklist-b",
  [switch]$Live,                 # without -Live this is a DRY RUN: keys stay OFF the whole time
  [switch]$AutoConfirm,          # DRY RUN only: answer Yes to every prompt without showing pop-ups
  [double[]]$Ramp = @(0.10, 0.15, 0.20, 0.25),   # brightness cap steps; first must be <= 0.10
  [int]$AnswerTimeoutSec = 180,  # no answer within this time counts as No (blackout)
  [int]$AutoNoAtStep = 0,        # DRY RUN testing only: with -AutoConfirm, answer No at this step number
  [string]$SfxDir = (Join-Path $PSScriptRoot 'nick-dubstep-sfx'),
  [switch]$MuteSfx,              # silence all dubstep SFX cues
  [switch]$PreviewLiveText       # with -AutoConfirm: log the LIVE wording of every pop-up without showing any or turning keys on
)
# Gate 2 Checklist B (first light) walkthrough for the operator at the unit (Nick).
# Every physical action and every observation is a pop-up with dubstep SFX cues that needs Yes to continue.
# Any No, any timeout, or any unexpected state blacks out immediately and ends the run.
# Heartbeats are sent from the main loop while waiting for an answer, so the UI watchdog only trips when the
# script is told to test it or if this script dies (fail-safe: no heartbeat -> blackout within ~1.5 s).

$ErrorActionPreference = 'Continue'
if ($AutoConfirm -and $Live) { throw 'AutoConfirm is for dry runs only' }
if ($PreviewLiveText -and -not $AutoConfirm) { throw 'PreviewLiveText needs -AutoConfirm (keys stay OFF, no pop-ups)' }
$TL = $Live -or $PreviewLiveText   # LIVE wording and key tracking; hardware behaviour still follows $Live/$AutoConfirm
if ($Ramp[0] -gt 0.10) { throw 'First brightness step must be 10% or less' }
if (($Ramp | Measure-Object -Maximum).Maximum -gt 0.5) { throw 'Ramp above 50% is out of scope for first light' }

$repo = 'C:\Users\nickt\Code\lasercube-control'
$asker = Join-Path $PSScriptRoot 'nick-ask.ps1'
$base = 'http://127.0.0.1:8766'
$mode = if ($TL) { 'LIVE' } else { 'DRY RUN - KEYS STAY OFF' }
New-Item -ItemType Directory -Force $Ev | Out-Null
"{}" | Set-Content -Encoding ascii "$Ev\empty.json"
$t0 = Get-Date
$script:server = $null; $script:stepNo = 0
$script:keysOn = $false; $script:estopIn = $true   # what the keys / E-stop SHOULD be right now (tracked from Nick's answers)

$script:sfxMap = @{
  riser_wobble     = '01_get_nick_riser_wobble.wav'
  halftime_groove  = '02_get_nick_halftime_groove.wav'
  bass_cannon      = '03_get_nick_bass_cannon.wav'
  airhorn_sub      = '04_get_nick_airhorn_sub.wav'
  arming_riser     = '05_arming_tension_riser.wav'
  pass_chord       = '06_step_pass_chord_stab.wav'
  pass_chime       = '07_step_pass_laser_chime.wav'
  vinyl_brake      = '08_blackout_vinyl_brake.wav'
  reactor_down     = '09_blackout_reactor_down.wav'
  first_light_drop = '10_complete_first_light_drop.wav'
}

function PlaySfx([string]$cue) {
  if ($AutoConfirm -or $MuteSfx -or -not $cue -or $cue -eq 'none') { return }
  try {
    $file = $script:sfxMap[$cue]
    if ($file -and $SfxDir) {
      $wav = Join-Path $SfxDir $file
      if (Test-Path $wav) {
        $p = New-Object System.Media.SoundPlayer $wav
        $p.Play()  # non-blocking: never delays blackout or heartbeat
        return
      }
    }
    [System.Media.SystemSounds]::Asterisk.Play()
  } catch { }
}

function Log([string]$m) { $line = "{0} {1,8:N1}s  {2}" -f (Get-Date -Format HH:mm:ss), ((Get-Date) - $t0).TotalSeconds, $m; Add-Content -Encoding utf8 "$Ev\timeline.txt" $line; Write-Host $line }   # Write-Host, not Write-Output: Ask must return only $true/$false
function Post([string]$p, $obj = @{}) {
  $tmp = "$Ev\body.json"; ($obj | ConvertTo-Json -Depth 6 -Compress) | Set-Content -Encoding ascii $tmp
  curl.exe -s -m 3 -o NUL -w "%{http_code}" -X POST -H "Origin: $base" -H "Content-Type: application/json" --data-binary "@$tmp" "$base$p"
}
# Every state read also sends a UI heartbeat (unless the watchdog test has paused them), so no gap between steps can trip the watchdog by accident.
$script:hbPaused = $false
function Beat { if ($script:server -and -not $script:hbPaused) { curl.exe -s -m 1 -o NUL -X POST -H "Origin: $base" -H "Content-Type: application/json" --data-binary "@$Ev\empty.json" "$base/api/heartbeat" } }
function State { Beat; try { curl.exe -s -m 3 "$base/api/state" | ConvertFrom-Json } catch { $null } }
function Brief($s) { if (-not $s) { return 'NO RESPONSE' }; "state=$($s.output_state) connected=$($s.usb.connected) cap=$($s.safety.brightness_cap) pattern=$($s.pattern) zone_clipped=$($s.telemetry.zone_clipped_points) last_error=$($s.usb.last_error) last_event=$($s.last_event)" }
function Blackout([string]$why, [switch]$Silent) {
  $c = Post '/api/blackout'
  if (-not $Silent) { PlaySfx 'vinyl_brake' }
  Log "BLACKOUT ($why) -> HTTP $c; $(Brief (State))"
}

function Finish([string]$why, [switch]$Passed) {
  Blackout $why -Silent
  $null = Post '/api/usb/disconnect'
  if ($script:server) { Stop-Process -Id $script:server.Id -Confirm:$false -ErrorAction SilentlyContinue; $script:server = $null; Log 'server stopped' }
  $endCue = if ($Passed) { 'first_light_drop' } else { 'vinyl_brake' }
  Tell "$why`n`nThe light is DARK for good and the software is disconnected.`n`nNow: turn BOTH keys OFF and press the E-stop in. Click OK when done." -Cue $endCue -Keys 'KEYS: TURN BOTH OFF NOW   |   E-STOP: PRESS IT IN NOW'
  Log "END: $why"
  exit
}

function KeysLine {
  if (-not $script:keysOn) { 'KEYS: OFF   |   E-STOP: PRESSED IN' }
  elseif ($script:estopIn) { 'KEYS: ON   |   E-STOP: PRESSED IN' }
  else { 'KEYS: ON   |   E-STOP: RELEASED - KEEP YOUR HAND ON IT' }
}
function Header([string]$keys) {
  $top = if ($TL) { '=== LIVE TEST - REAL LASER LIGHT POSSIBLE ===' } else { '=== DRY RUN - KEYS STAY OFF - NO LIGHT ===' }
  if (-not $keys) { $keys = KeysLine }
  $s = if ($script:server) { State } else { $null }
  if (-not $s) { $cube = 'CUBE: software NOT RUNNING (no USB connection, cannot emit)'; $light = 'NO' }
  else {
    $usb = if ($s.usb.connected) { 'USB CONNECTED' } else { 'USB NOT CONNECTED' }
    $sw = switch ($s.output_state) { 'laser_on' { "LASER ON at $([int]($s.safety.brightness_cap*100))%" } 'armed' { 'ARMED (blanked)' } default { 'DISARMED' } }
    $cube = "CUBE: $usb   |   software $sw"
    $light = if ($TL -and $script:keysOn -and -not $script:estopIn -and $s.output_state -eq 'laser_on' -and $s.usb.connected) { 'YES' } else { 'NO' }
  }
  "$top`n$keys`n$cube`nLIGHT EXPECTED RIGHT NOW: $light`n----------------------------------------------`n"
}

# Show a pop-up and wait for the answer while keeping the UI heartbeat alive. Returns $true only for Yes/OK.
function Ask([string]$text, [switch]$OkOnly, [switch]$NoHeartbeat, [string]$Cue = 'pass_chime', [string]$Keys = '', [switch]$AlwaysTimeout) {
  $script:stepNo++
  $title = "LaserCube first light [$mode] - step $($script:stepNo)"
  $full = (Header $Keys) + $(if ($OkOnly) { $text } else { "$text`n`nYES = done / yes.     NO = STOP (instant blackout)." })
  Add-Content -Encoding utf8 "$Ev\prompts-in-order.txt" "----- STEP $($script:stepNo)  [title: $title]  [sfx: $Cue] -----`n$full`n"
  Log "ASK #$($script:stepNo) [$Cue]: $($text -replace "`r?`n", ' / ')"
  if ($AutoConfirm) { for ($i = 0; $i -lt 3; $i++) { if (-not $NoHeartbeat -and $script:server) { $null = Post '/api/heartbeat' }; Start-Sleep -Milliseconds 200 }; if ($script:stepNo -eq $AutoNoAtStep) { Log '  -> auto No (dry run test of the stop path)'; return $false }; Log '  -> auto Yes (dry run)'; return $true }
  $msg = "$Ev\ask-msg.txt"; $ans = "$Ev\ask-ans.txt"; Remove-Item $ans -ErrorAction SilentlyContinue
  $full | Set-Content -Encoding utf8 $msg
  $effectiveCue = if ($MuteSfx) { 'none' } else { $Cue }
  $args2 = @('-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass', '-File', $asker, '-MsgFile', $msg, '-AnsFile', $ans, '-Title', "`"$title`"", '-SfxDir', "`"$SfxDir`"", '-Cue', $effectiveCue)
  if ($OkOnly) { $args2 += '-OkOnly' }
  if ($script:stepNo -eq 1) { $args2 += '-LoopSfx' }   # first pop-up: keep the music going until Nick starts
  $pp = Start-Process powershell.exe -ArgumentList $args2 -WindowStyle Hidden -PassThru   # hidden from the start: no console flash (nick-ask.ps1 spends the flag on its console)
  # Timeout only matters while light can be ON: before that, wait as long as the operator needs.
  $timed = $AlwaysTimeout -or ($script:server -and ((State).output_state -eq 'laser_on'))
  $deadline = if ($timed) { (Get-Date).AddSeconds($AnswerTimeoutSec) } else { [datetime]::MaxValue }
  if (-not $timed) { Log '  (no timeout: light cannot be ON at this step)' }
  while (-not (Test-Path $ans)) {
    if (-not $NoHeartbeat -and $script:server) { $null = Post '/api/heartbeat' }
    if ((Get-Date) -gt $deadline) { Stop-Process -Id $pp.Id -ErrorAction SilentlyContinue; Log '  -> TIMEOUT (treated as No)'; $script:timedOut = $true; return $false }
    Start-Sleep -Milliseconds 250
  }
  $a = (Get-Content $ans -Raw).Trim(); Log "  -> $a"
  return ($a -eq 'Yes' -or $a -eq 'OK')
}
function Tell([string]$text, [string]$Cue = 'pass_chime', [string]$Keys = '') { $null = Ask $text -OkOnly -Cue $Cue -Keys $Keys -AlwaysTimeout }
function Require([string]$text, [string]$stopWhy, [string]$Cue = 'pass_chime', [string]$Keys = '') { $script:timedOut = $false; if (-not (Ask $text -Cue $Cue -Keys $Keys)) { if ($script:timedOut) { Finish "Stopped: no answer within $AnswerTimeoutSec s (step $($script:stepNo))" } else { Finish "Stopped: $stopWhy" } } }
function Expect([string]$what, [scriptblock]$ok) { $s = State; if (-not (& $ok $s)) { Log "UNEXPECTED: $what; $(Brief $s)"; Finish "Stopped: unexpected state ($what)" }; Log "ok: $what; $(Brief $s)" }
function SetSafety([hashtable]$changes) {
  $cfg = (State).safety; foreach ($k in $changes.Keys) { $cfg.$k = $changes[$k] }
  $c = Post '/api/config' @{ safety = $cfg }; Log "config $(($changes.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ', ') -> HTTP $c"
}
function LaserOn([double]$cap) {
  $null = Post '/api/cue' @{ id = 1 }      # Test Grid (scanned, moving beam)
  SetSafety @{ brightness_cap = $cap }
  $null = Post '/api/arm_step'; $null = Post '/api/laser_on'
  Expect "LASER ON at $([int]($cap*100))% Test Grid" { param($s) $s.output_state -eq 'laser_on' -and $s.usb.connected -and [math]::Abs($s.safety.brightness_cap - $cap) -lt 0.001 }
}

Log "=== Checklist B walkthrough, mode: $mode, ramp: $($Ramp -join ', '), sfx: $SfxDir, code: $(git -C $repo log --oneline -1) ==="

# ---------- Preflight (software not running yet, keys OFF) ----------

Require "Hi Nick. This walks you through the first live test of the LaserCube. Each pop-up asks for ONE thing.`nAnswer NO at any time to stop: the laser goes DARK instantly.`nThe light comes ON 5 times (always at 10%, brighter only at the very end) and goes DARK 5 times.`n`nRight now both keys must be OFF and the E-stop pressed in. Is that so?" 'keys/E-stop not in safe state at start' -Cue 'riser_wobble'
Require "EYEWEAR: Is everyone in the room wearing laser safety glasses rated OD4+ for 445 nm (blue), 520 nm (green) AND 635 nm (red)?" 'eyewear'
Require "ROOM: Is the LaserCube aimed at a matte wall or screen, with NO mirrors, glass, metal or other shiny things in or near the beam path?" 'beam path not clear'
Require "PEOPLE: Is everyone out of the projection area and away from the front of the unit, and will no one walk into it during the test?" 'people in zone'
Require "HEIGHT: Is the projection area either fully on the wall above head height, or aimed so the beam can never cross anyone's eyes?" 'aim height'
Require "E-STOP: Put one hand on the E-stop now and keep it within reach for the whole test.`nReady?" 'E-stop not in reach'

# ---------- Software up, DISARMED, output flag verified 0 ----------
$env:RUST_LOG = 'debug'
$script:server = Start-Process -FilePath "$repo\target\debug\lasercube-control.exe" -ArgumentList 'serve','--allow-usb','--port','8766','--osc-port','9001' -WorkingDirectory $repo -RedirectStandardOutput "$Ev\serve-stdout.txt" -RedirectStandardError "$Ev\serve-log.txt" -NoNewWindow -PassThru
Log "server PID $($script:server.Id)"; Start-Sleep 3
Expect 'connected, DISARMED' { param($s) $s.usb.connected -and $s.output_state -eq 'disarmed' }
if (-not (Select-String -Path "$Ev\serve-log.txt" -Pattern 'GET_OUTPUT 0x81 verified 0' -Quiet)) { Finish 'Stopped: no 0x81 verified 0 on connect' }
Log 'ok: connect log shows GET_OUTPUT 0x81 verified 0'
$zone0 = (State).safety
SetSafety @{ brightness_cap = $Ramp[0] }

# ---------- B1: keys ON with software DISARMED -> must be dark ----------
if ($TL) {
  Require "KEYS ON (software is still DISARMED):`nTurn both keys ON, release the E-stop, then wait for the white light on the E-stop box to flash twice, then press the GREEN button ONCE.`n`nAfter that, is the LaserCube still DARK (no light at all)?`n(Any light -> press NO and hit the E-stop.)" 'light seen while DISARMED (or keys not turned on)' -Cue 'arming_riser' -Keys 'KEYS: OFF -> TURN BOTH ON IN THIS STEP   |   E-STOP: RELEASE IT IN THIS STEP'
  $script:keysOn = $true; $script:estopIn = $false
} else {
  Require "DRY RUN: do NOT turn the keys on. Leave the E-stop pressed in.`nClick YES to continue the dry run." 'dry run stopped' -Cue 'halftime_groove'
}

# ---------- B2: first light, 10% or less, moving pattern ----------
Require "LIGHT ON #1 of 5 (at $([int]($Ramp[0]*100))%): after you click YES the light comes ON as a dim scanned grid.`nHand on the E-stop. Ready?" 'not ready for first light' -Cue 'arming_riser'
LaserOn $Ramp[0]
Require "LIGHT is ON at $([int]($Ramp[0]*100))%. Do you see the test grid on the wall, inside the expected area, dim, with no stray beams anywhere else in the room?" 'first light looked wrong' -Cue 'pass_chord'

# ---------- B3a: E-stop blanks ----------
Require "DARK #1 - E-STOP TEST: press the E-stop NOW.`nDid the light go DARK instantly?" 'E-stop did not blank' -Cue 'bass_cannon' -Keys $(if ($TL) { 'KEYS: ON   |   E-STOP: PRESS IT IN THIS STEP' } else { '' })
if ($TL) { $script:estopIn = $true }
Blackout 'software disarm after E-stop test' -Silent
Expect 'DISARMED after E-stop test' { param($s) $s.output_state -eq 'disarmed' }
Require "Software is now DISARMED. Release the E-stop, then wait for the white light to flash twice, then press the GREEN button ONCE.`nDoes it STAY DARK?" 'light came back after E-stop release' -Keys $(if ($TL) { 'KEYS: ON   |   E-STOP: RELEASE IT IN THIS STEP (software stays DISARMED)' } else { '' })
if ($TL) { $script:estopIn = $false }

# ---------- B3b: software blackout blanks ----------
Require "LIGHT ON #2 of 5 (at $([int]($Ramp[0]*100))%): after you click YES the light comes ON again. Hand on the E-stop. Ready?" 'not ready' -Cue 'arming_riser'
LaserOn $Ramp[0]
Require "LIGHT is ON at $([int]($Ramp[0]*100))%. Is the test grid back on the wall?" 'no light after re-arm'
Require "DARK #2 - SOFTWARE TEST: after you click YES, the computer cuts the light about 2 seconds later. Watch the wall." 'stopped before blackout test'
for ($i = 0; $i -lt 8; $i++) { $null = Post '/api/heartbeat'; Start-Sleep -Milliseconds 250 }   # keep heartbeats going so only the blackout can cut it
Expect 'still LASER ON just before blackout' { param($s) $s.output_state -eq 'laser_on' }
Blackout 'software BLACKOUT test'
Expect 'DISARMED after software blackout' { param($s) $s.output_state -eq 'disarmed' }
Require "Did the light go DARK instantly when the computer cut it?" 'software blackout did not blank'

# ---------- B3c: USB unplug blanks ----------
Require "LIGHT ON #3 of 5 (at $([int]($Ramp[0]*100))%) for the USB unplug test. Hand on the E-stop. Ready?" 'not ready' -Cue 'arming_riser'
LaserOn $Ramp[0]
Require "DARK #3 - UNPLUG TEST: pull the Micro-USB cable out of the LaserCube NOW, then click YES.`nDid the light go DARK instantly?" 'unplug did not blank' -Cue 'airhorn_sub'
if ($AutoConfirm) { Log 'dry run: no physical unplug, skipping disconnect check'; Blackout 'dry-run stand-in for unplug' -Silent }
else {
  $until = (Get-Date).AddSeconds(5); while ((State).usb.connected -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 200 }
  Expect 'disconnected + DISARMED after unplug' { param($s) -not $s.usb.connected -and $s.output_state -eq 'disarmed' }
}
Require "Plug the Micro-USB back in now.`nDoes it STAY DARK?" 'light after replug'
Start-Sleep 3
Expect 'still DISARMED after replug' { param($s) $s.output_state -eq 'disarmed' }
if (-not $AutoConfirm) {
  $null = Post '/api/usb/connect'; Start-Sleep 2
  Expect 'reconnected by hand, DISARMED' { param($s) $s.usb.connected -and $s.output_state -eq 'disarmed' }
  if (@(Select-String -Path "$Ev\serve-log.txt" -Pattern 'GET_OUTPUT 0x81 verified 0').Count -lt 2) { Finish 'Stopped: reconnect did not log 0x81 verified 0' }
  Log 'ok: reconnect logged GET_OUTPUT 0x81 verified 0'
}

# ---------- B3d: watchdog blanks ----------
Require "LIGHT ON #4 of 5 (at $([int]($Ramp[0]*100))%) for the watchdog test. Hand on the E-stop. Ready?" 'not ready' -Cue 'arming_riser'
LaserOn $Ramp[0]
Require "DARK #4 - WATCHDOG TEST: after you click YES, the computer goes silent on purpose (like a crash). You'll hear one chord hit; the light should go DARK about 1.5 s after it." 'stopped before watchdog test'
$script:hbPaused = $true   # watchdog test: no heartbeats from here until it trips
PlaySfx 'pass_chord'; $tq = Get-Date
$until = (Get-Date).AddSeconds(4); while ((State).output_state -ne 'disarmed' -and (Get-Date) -lt $until) { Start-Sleep -Milliseconds 100 }
$wd = ((Get-Date) - $tq).TotalMilliseconds
Expect ("watchdog disarmed after {0:N0} ms" -f $wd) { param($s) $s.output_state -eq 'disarmed' }
$script:hbPaused = $false
Require "Did the light go DARK about 1.5 seconds after the chord hit?" 'watchdog did not blank'

# ---------- B4: scan zone and horizon floor clip ----------
Require "LIGHT ON #5 of 5 (at $([int]($Ramp[0]*100))%) for the zone test. It STAYS ON from here to the end. The allowed area will shrink: narrower left/right, and nothing below the middle (horizon floor). Ready?" 'not ready' -Cue 'arming_riser'
LaserOn $Ramp[0]
Require "LIGHT is ON at $([int]($Ramp[0]*100))%. Note where the grid is now (full size). Click YES to shrink the allowed zone." 'stopped before zone test'
$clip0 = (State).telemetry.zone_clipped_points
SetSafety @{ x_min = -0.3; x_max = 0.3; y_min = 0.0 }
for ($i = 0; $i -lt 4; $i++) { $null = State; Start-Sleep -Milliseconds 250 }
$clip1 = (State).telemetry.zone_clipped_points; Log "zone_clipped_points $clip0 -> $clip1"
Require "Still ON at $([int]($Ramp[0]*100))%. Is the grid now about HALF as wide, with NOTHING below the middle line (the horizon floor)?" 'zone/horizon clip not as expected'
SetSafety @{ x_min = $zone0.x_min; x_max = $zone0.x_max; y_min = $zone0.y_min }
Require "Zone restored, still ON at $([int]($Ramp[0]*100))%. Is the grid back to its full size and still inside the safe area on the wall?" 'zone restore looked wrong'

# ---------- B5: brightness ramp ----------
$prev = $Ramp[0]
foreach ($cap in ($Ramp | Select-Object -Skip 1)) {
  Require "BRIGHTER: click YES to raise the light from $([int]($prev*100))% to $([int]($cap*100))%. Hand on the E-stop." "stopped before $([int]($cap*100))%" -Cue 'arming_riser'
  SetSafety @{ brightness_cap = $cap }
  Expect "cap now $cap and still LASER ON" { param($s) $s.output_state -eq 'laser_on' -and [math]::Abs($s.safety.brightness_cap - $cap) -lt 0.001 }
  Require "LIGHT is ON at $([int]($cap*100))%. Everything OK: no unexpected reflections, nothing hot or smelling, beam only on the wall?" "problem at $([int]($cap*100))%" -Cue 'pass_chord'; $prev = $cap
}

Finish "TEST COMPLETE. All steps answered YES (max brightness $([int](($Ramp | Measure-Object -Maximum).Maximum*100))%). Thank you, Nick!" -Passed










