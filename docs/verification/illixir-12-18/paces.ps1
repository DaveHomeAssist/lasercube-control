# Run the live engine on :8766 through its cues, soft blank and hard blackout, sampling /api/live.
# Requires the engine already LASER ON (armed by the operator at the cube). Never arms, never changes the dimmer.
param([int]$Port = 8766, [int]$Dwell = 6, [string]$Log = "C:\Users\nickt\LaserCube-lock\paces-$(Get-Date -Format yyyyMMdd-HHmmss).log")
$base = "http://127.0.0.1:$Port"
$h = @{ Origin = $base }
function Post($path, $body) { Invoke-RestMethod -Method Post -Uri "$base$path" -Headers $h -ContentType 'application/json' -Body ($body | ConvertTo-Json -Compress) -TimeoutSec 3 | Out-Null }
function Sample($tag) {
  $s = Invoke-RestMethod "$base/api/state" -TimeoutSec 3; $l = $s.live
  $line = "{0,-22} state={1,-9} cue={2,-2} out={3,-5} sps={4,6:N0} lit={5,4:P0} rgb={6,3}/{7,3}/{8,3} ring={9,3} drops={10} cam={11} therm={12} | {13}" -f `
    $tag, $s.output_state, $s.active_cue, $l.cube_output_enabled, $l.samples_per_sec, $l.lit_fraction, $l.peak_r, $l.peak_g, $l.peak_b, $l.ring_free, $l.usb_drops, $l.cam.verdict, $l.thermal.level, $l.verdict
  Add-Content -Path $Log -Value $line; Write-Host $line
  return $s
}
$s = Sample 'start'
if ($s.output_state -ne 'laser_on') { "Not LASER ON (state $($s.output_state)); stopping. Arm and press Laser on at the console first." | Tee-Object -FilePath $Log -Append; return }
$cap = $s.safety.brightness_cap; "dimmer cap {0:P0} (unchanged by this run)" -f $cap | Tee-Object -FilePath $Log -Append

foreach ($c in $s.cues | Where-Object { $_.pattern -ne 'clip' }) {
  Post '/api/cue' @{ id = $c.id }
  Start-Sleep -Seconds $Dwell
  $s = Sample ("cue {0} {1}" -f $c.id, $c.label)
  if ($s.output_state -ne 'laser_on') { "Output left LASER ON during cue $($c.id); stopping the run." | Tee-Object -FilePath $Log -Append; return }
}

Post '/api/cue' @{ id = 1 }; Start-Sleep 3; Sample 'back to Test Grid' | Out-Null
Post '/api/blank' @{}; Start-Sleep 3; Sample 'soft blank' | Out-Null
Post '/api/cue' @{ id = 1 }; Start-Sleep 3; Sample 'unblank -> Test Grid' | Out-Null

$t0 = Get-Date; Post '/api/blackout' @{}
do { Start-Sleep -Milliseconds 50; $s = Invoke-RestMethod "$base/api/state" -TimeoutSec 3 } while ($s.live.cube_output_enabled -and ((Get-Date) - $t0).TotalSeconds -lt 5)
"blackout: cube output flag off after {0:N0} ms" -f ((Get-Date) - $t0).TotalMilliseconds | Tee-Object -FilePath $Log -Append
Start-Sleep 2; Sample 'after blackout' | Out-Null
"log: $Log"
