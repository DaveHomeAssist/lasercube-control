<#
.SYNOPSIS
    Non-blocking dubstep SFX player for LaserCube walkthrough scripts on Windows.
.EXAMPLE
    .\play-sfx.ps1 -Cue riser_wobble
    .\play-sfx.ps1 -Cue vinyl_brake -Sync
    .\play-sfx.ps1 -Cue riser_wobble -Speak "Nick. Eyewear on. Laser check."
#>
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet(
        'riser_wobble',
        'halftime_groove',
        'bass_cannon',
        'airhorn_sub',
        'arming_riser',
        'pass_chord',
        'pass_chime',
        'vinyl_brake',
        'reactor_down',
        'first_light_drop'
    )]
    [string]$Cue,

    [switch]$Sync,

    [string]$Speak = ''
)

$map = @{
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

$wavPath = Join-Path $PSScriptRoot $map[$Cue]
if (-not (Test-Path $wavPath)) {
    throw "Missing sample file: $wavPath"
}

$player = New-Object System.Media.SoundPlayer $wavPath
$player.Load()
if ($Sync) {
    $player.PlaySync()
} else {
    $player.Play()
}

if ($Speak -ne '') {
    Add-Type -AssemblyName System.Speech
    $synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
    $synth.Rate = -1
    $synth.Volume = 85
    if ($Sync) {
        $synth.Speak($Speak)
    } else {
        $synth.SpeakAsync($Speak) | Out-Null
    }
}
