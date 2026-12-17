param(
  [string]$MsgFile,
  [string]$AnsFile,
  [string]$Title = 'LaserCube',
  [switch]$OkOnly,
  [string]$SfxDir = '',
  [string]$Cue = 'pass_chime',
  [switch]$PlayOnly              # play the cue and exit (used for blackout / watchdog cues)
)
# Pop-up helper for `lasercube-control walkthrough run` on Windows.
# Shows one top-most pop-up with an SFX cue and writes the button pressed (Yes / No / OK) to $AnsFile.
# The runner owns all safety behaviour (timeouts, heartbeat, blackout); this file only asks.
# A richer window can replace this file: it gets the same arguments, and the runner also writes
# the structured header to ask-view.json next to $MsgFile. It must write Yes, No or OK to $AnsFile.
Add-Type -AssemblyName System.Windows.Forms

$sfxMap = @{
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

function Play-Cue([string]$cue, [switch]$Sync) {
  if (-not $cue -or $cue -eq 'none') { return }
  try {
    $file = $sfxMap[$cue]
    if ($file -and $SfxDir) {
      $wav = Join-Path $SfxDir $file
      if (Test-Path $wav) {
        $player = New-Object System.Media.SoundPlayer $wav
        if ($Sync) { $player.PlaySync() } else { $player.Play() }   # Play() is non-blocking: the dialog appears at once
        return
      }
    }
    [System.Media.SystemSounds]::Asterisk.Play()
  } catch { }
}

if ($PlayOnly) { Play-Cue $Cue -Sync; exit }

$t = Get-Content -Raw -Encoding UTF8 $MsgFile
Play-Cue $Cue
$f = New-Object System.Windows.Forms.Form
$f.TopMost = $true
$buttons = if ($OkOnly) { [System.Windows.Forms.MessageBoxButtons]::OK } else { [System.Windows.Forms.MessageBoxButtons]::YesNo }
$r = [System.Windows.Forms.MessageBox]::Show($f, $t, $Title, $buttons, [System.Windows.Forms.MessageBoxIcon]::Warning)
"$r" | Set-Content $AnsFile
