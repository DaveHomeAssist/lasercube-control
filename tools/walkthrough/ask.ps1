param(
  [string]$MsgFile,
  [string]$AnsFile,
  [string]$Title = 'LaserCube',
  [switch]$OkOnly,
  [string]$SfxDir = '',
  [string]$Cue = 'pass_chime',
  [string]$ThirdLabel = '',      # find_light prompts: a third button (e.g. "I DON'T SEE ANYTHING"), answer "Unseen"
  [switch]$LoopSfx,              # keep the cue looping until the operator answers
  [switch]$PlayOnly,             # play the cue and exit (used for blackout / watchdog cues)
  [string]$SnapshotPng = ''      # testing only: render the window to this PNG and exit without an answer
)
# Pop-up helper for `lasercube-control walkthrough run` on Windows.
# Shows one top-most styled window with an SFX cue and writes the answer to $AnsFile:
# Yes, No, OK, or Unseen (only when -ThirdLabel is given).
# The runner owns all safety behaviour (timeouts, heartbeat, blackout); this file only asks.
# Border colour follows the status header: steel = safe, amber = keys on or armed, red = LIGHT EXPECTED: YES.
# Esc, Enter on the default (NO) button, or closing the window counts as No.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
# The runner starts PowerShell with a hidden window so no console flashes. Windows applies that
# "hidden" flag to the first ShowWindow call, so spend it on the console; the form then shows normally.
try {
  Add-Type -Namespace LcAsk -Name Win -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int n);'
  [void][LcAsk.Win]::ShowWindow([LcAsk.Win]::GetConsoleWindow(), 0)
} catch { }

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

$script:player = $null
function Play-Cue([string]$cue, [switch]$Sync) {
  if (-not $cue -or $cue -eq 'none') { return }
  try {
    $file = $sfxMap[$cue]
    if ($file -and $SfxDir) {
      $wav = Join-Path $SfxDir $file
      if (Test-Path $wav) {
        $script:player = New-Object System.Media.SoundPlayer $wav
        if ($Sync) { $script:player.PlaySync() } elseif ($LoopSfx) { $script:player.PlayLooping() } else { $script:player.Play() }
        return
      }
    }
    [System.Media.SystemSounds]::Exclamation.Play()
    [console]::Beep(880, 250); [console]::Beep(1175, 250); [console]::Beep(880, 250); [console]::Beep(1175, 250)
  } catch { }
}

if ($PlayOnly) { Play-Cue $Cue -Sync; exit }

$t = (Get-Content -Raw -Encoding UTF8 $MsgFile).TrimEnd()
if (-not $SnapshotPng) { Play-Cue $Cue }

# ---- split the status header (above the ---- rule) from the one action ----
$lines = $t -split "`r?`n"
$div = -1; for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match '^-{10,}$') { $div = $i; break } }
if ($div -ge 1) { $status = ($lines[0..($div - 1)] -join "`r`n"); $action = (($lines[($div + 1)..($lines.Count - 1)]) -join "`r`n").Trim() } else { $status = ''; $action = $t }
# The buttons say it all: drop the plain-text answer hints.
$action = ($action -replace 'YES = done / yes\.\s+NO = STOP \(instant blackout\)\.', '')
$action = ($action -replace "YES = I see laser light\.\s*\r?\nI DON'T SEE ANYTHING = nothing yet \(the next try is brighter\)\.\s*\r?\nNO = STOP \(instant blackout\)\.", '').Trim()

# ---- colour by state ----
$steel = [System.Drawing.Color]::FromArgb(110, 140, 170); $amber = [System.Drawing.Color]::FromArgb(245, 166, 35); $red = [System.Drawing.Color]::FromArgb(230, 45, 45)
$accent = $steel
if ($status -match 'LIGHT EXPECTED RIGHT NOW: YES') { $accent = $red }
elseif ($status -match 'KEYS: ON|ARMED|LASER ON') { $accent = $amber }

function Get-Font([float]$size, [System.Drawing.FontStyle]$style = [System.Drawing.FontStyle]::Regular) {
  foreach ($n in 'Bahnschrift SemiCondensed', 'Bahnschrift', 'Segoe UI') {
    $fo = New-Object System.Drawing.Font($n, $size, $style)
    if ($fo.Name -eq $n) { return $fo }
  }
  return New-Object System.Drawing.Font('Segoe UI', $size, $style)
}
$bold = [System.Drawing.FontStyle]::Bold
$bg = [System.Drawing.Color]::FromArgb(14, 15, 18); $fg = [System.Drawing.Color]::FromArgb(236, 238, 242)

$f = New-Object System.Windows.Forms.Form
$f.Text = $Title; $f.TopMost = $true; $f.StartPosition = 'CenterScreen'
$f.FormBorderStyle = 'FixedDialog'; $f.MaximizeBox = $false; $f.MinimizeBox = $false
$f.ClientSize = New-Object System.Drawing.Size(960, 640)
$f.BackColor = $accent; $f.Padding = New-Object System.Windows.Forms.Padding(12)   # thick coloured border
$f.KeyPreview = $true

$inner = New-Object System.Windows.Forms.TableLayoutPanel
$inner.Dock = 'Fill'; $inner.BackColor = $bg; $inner.ColumnCount = 1; $inner.RowCount = 3
$inner.Padding = New-Object System.Windows.Forms.Padding(24, 18, 24, 18)
[void]$inner.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, 100)))
[void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::AutoSize)))
[void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Percent, 100)))
[void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Absolute, 100)))
$f.Controls.Add($inner)

$st = New-Object System.Windows.Forms.Label
$st.AutoSize = $true; $st.MaximumSize = New-Object System.Drawing.Size(900, 0)
$st.Text = ($status -replace '(?m)^\*\*\* (.*) \*\*\*\s*$', '$1'); $st.ForeColor = $accent; $st.Font = Get-Font 14 $bold
$st.Margin = New-Object System.Windows.Forms.Padding(0, 0, 0, 12)
$inner.Controls.Add($st, 0, 0)

$ac = New-Object System.Windows.Forms.Label
$ac.Dock = 'Fill'; $ac.Text = $action; $ac.ForeColor = $fg; $ac.TextAlign = 'MiddleCenter'
$size = if ($action.Length -gt 420) { 16 } elseif ($action.Length -gt 220) { 20 } else { 26 }
$ac.Font = Get-Font $size $bold
$inner.Controls.Add($ac, 0, 1)

$bar = New-Object System.Windows.Forms.TableLayoutPanel
$bar.Dock = 'Fill'; $bar.RowCount = 1; $bar.BackColor = $bg; $bar.Margin = New-Object System.Windows.Forms.Padding(0)
[void]$bar.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Percent, 100)))
$script:answer = if ($OkOnly) { 'OK' } else { 'No' }   # closing the window = No

function New-Btn([string]$text, [System.Drawing.Color]$back, [string]$ans, [float]$fs = 22) {
  $b = New-Object System.Windows.Forms.Button
  $b.Text = $text; $b.Dock = 'Fill'; $b.FlatStyle = 'Flat'; $b.FlatAppearance.BorderSize = 0
  $b.BackColor = $back; $b.ForeColor = [System.Drawing.Color]::White; $b.Font = Get-Font $fs $bold
  $b.Margin = New-Object System.Windows.Forms.Padding(8, 6, 8, 0); $b.Tag = $ans
  $b.Add_Click({ $script:answer = $this.Tag; $f.Close() })
  return $b
}
function Add-Cols([int]$n) {
  $bar.ColumnCount = $n
  for ($k = 0; $k -lt $n; $k++) { [void]$bar.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, (100 / $n)))) }
}
$green = [System.Drawing.Color]::FromArgb(40, 120, 70); $stop = [System.Drawing.Color]::FromArgb(200, 30, 30)
if ($OkOnly) {
  Add-Cols 1
  $okB = New-Btn 'OK' ([System.Drawing.Color]::FromArgb(60, 70, 85)) 'OK'; $bar.Controls.Add($okB, 0, 0); $focusB = $okB
} elseif ($ThirdLabel) {
  Add-Cols 3
  $yesB = New-Btn "&YES`nI see light" $green 'Yes' 20
  $unB  = New-Btn $ThirdLabel ([System.Drawing.Color]::FromArgb(70, 90, 120)) 'Unseen' 17
  $noB  = New-Btn "NO`nBLACKOUT" $stop 'No' 20
  $bar.Controls.Add($yesB, 0, 0); $bar.Controls.Add($unB, 1, 0); $bar.Controls.Add($noB, 2, 0); $focusB = $noB
} else {
  Add-Cols 2
  $yesB = New-Btn '&YES' $green 'Yes'
  $noB  = New-Btn 'NO  /  BLACKOUT' $stop 'No'
  $bar.Controls.Add($yesB, 0, 0); $bar.Controls.Add($noB, 1, 0); $focusB = $noB
}
$inner.Controls.Add($bar, 0, 2)

# Esc = No (OK on an info-only window). Focus starts on NO, so a stray Enter or Space never answers YES.
$f.Add_KeyDown({ if ($_.KeyCode -eq [System.Windows.Forms.Keys]::Escape) { $_.Handled = $true; $f.Close() } })
$f.Add_Shown({ $f.Activate(); [void]$focusB.Focus() })

if ($SnapshotPng) {
  $f.Show(); for ($i = 0; $i -lt 5; $i++) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 80 }
  $bmp = New-Object System.Drawing.Bitmap($f.Width, $f.Height); $f.DrawToBitmap($bmp, (New-Object System.Drawing.Rectangle(0, 0, $f.Width, $f.Height)))
  $bmp.Save($SnapshotPng, [System.Drawing.Imaging.ImageFormat]::Png); $f.Close(); exit
}
[void]$f.ShowDialog()
if ($script:player) { try { $script:player.Stop() } catch { } }
"$($script:answer)" | Set-Content $AnsFile
