param(
  [string]$MsgFile,
  [string]$AnsFile,
  [string]$Title = 'LaserCube',
  [switch]$OkOnly,
  [string]$SfxDir = '',
  [string]$Cue = 'pass_chime',
  [switch]$LoopSfx,           # keep the cue looping until the operator answers
  [string]$SnapshotPng = ''   # testing only: render the window to this PNG and exit without waiting for an answer
)
# Shows one top-most styled pop-up with a dubstep SFX cue for the operator and writes the button pressed to $AnsFile
# ("Yes", "No" or "OK" - same answers as the old MessageBox, so the runner does not change).
# Border colour follows the status header: steel = dark/safe, amber = keys on or armed, red = LIGHT EXPECTED: YES.
# Esc, or closing the window, counts as No.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
# Launched with a hidden console (no flash). Windows applies the launcher's "hidden" flag to the FIRST ShowWindow call,
# so spend it on the console here; the form then shows normally.
Add-Type -Namespace Nick -Name Win -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int n);'
[void][Nick.Win]::ShowWindow([Nick.Win]::GetConsoleWindow(), 0)
$t = (Get-Content -Raw $MsgFile).TrimEnd()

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

if (-not $SnapshotPng -and $Cue -and $Cue -ne 'none') {
  try {
    $played = $false
    $file = $sfxMap[$Cue]
    if ($file -and $SfxDir) {
      $wav = Join-Path $SfxDir $file
      if (Test-Path $wav) { $player = New-Object System.Media.SoundPlayer $wav; if ($LoopSfx) { $player.PlayLooping() } else { $player.Play() }; $played = $true }   # non-blocking
    }
    if (-not $played) {
      [System.Media.SystemSounds]::Exclamation.Play(); [console]::Beep(880,250); [console]::Beep(1175,250); [console]::Beep(880,250); [console]::Beep(1175,250)
    }
  } catch { }
}

# ---- split status header (above the ---- divider) from the one action ----
$lines = $t -split "`r?`n"
$div = -1; for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match '^-{10,}$') { $div = $i; break } }
if ($div -ge 1) { $status = ($lines[0..($div-1)] -join "`r`n"); $action = (($lines[($div+1)..($lines.Count-1)]) -join "`r`n").Trim() } else { $status = ''; $action = $t }
$action = ($action -replace 'YES = done / yes\.\s+NO = STOP \(instant blackout\)\.', '').Trim()

# ---- colour by state ----
$steel = [System.Drawing.Color]::FromArgb(110, 140, 170); $amber = [System.Drawing.Color]::FromArgb(245, 166, 35); $red = [System.Drawing.Color]::FromArgb(230, 45, 45)
$accent = $steel
if ($status -match 'LIGHT EXPECTED RIGHT NOW: YES') { $accent = $red }
elseif ($status -match 'KEYS: ON|TURN BOTH ON|software ARMED|LASER ON') { $accent = $amber }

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
$f.ClientSize = New-Object System.Drawing.Size(900, 620)
$f.BackColor = $accent; $f.Padding = New-Object System.Windows.Forms.Padding(12)   # thick coloured border
$f.KeyPreview = $true

$inner = New-Object System.Windows.Forms.TableLayoutPanel
$inner.Dock = 'Fill'; $inner.BackColor = $bg; $inner.ColumnCount = 1; $inner.RowCount = 3
$inner.Padding = New-Object System.Windows.Forms.Padding(24, 18, 24, 18)
[void]$inner.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, 100)))
[void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::AutoSize)))
[void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Percent, 100)))
[void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Absolute, 96)))
$f.Controls.Add($inner)

$st = New-Object System.Windows.Forms.Label
$st.AutoSize = $true; $st.MaximumSize = New-Object System.Drawing.Size(840, 0)
$st.Text = ($status -replace '(?m)^=== (.*) ===\s*$', '$1'); $st.ForeColor = $accent; $st.Font = Get-Font 15 $bold
$st.Margin = New-Object System.Windows.Forms.Padding(0, 0, 0, 12)
$inner.Controls.Add($st, 0, 0)

$ac = New-Object System.Windows.Forms.Label
$ac.Dock = 'Fill'; $ac.Text = $action; $ac.ForeColor = $fg; $ac.TextAlign = 'MiddleCenter'
$size = if ($action.Length -gt 420) { 16 } elseif ($action.Length -gt 220) { 19 } else { 24 }
$ac.Font = Get-Font $size $bold
$inner.Controls.Add($ac, 0, 1)

$bar = New-Object System.Windows.Forms.TableLayoutPanel
$bar.Dock = 'Fill'; $bar.RowCount = 1; $bar.BackColor = $bg; $bar.Margin = New-Object System.Windows.Forms.Padding(0)
[void]$bar.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Percent, 100)))
$script:answer = if ($OkOnly) { 'OK' } else { 'No' }   # closing the window = No

function New-Btn([string]$text, [System.Drawing.Color]$back, [string]$ans) {
  $b = New-Object System.Windows.Forms.Button
  $b.Text = $text; $b.Dock = 'Fill'; $b.FlatStyle = 'Flat'; $b.FlatAppearance.BorderSize = 0
  $b.BackColor = $back; $b.ForeColor = [System.Drawing.Color]::White; $b.Font = Get-Font 22 $bold
  $b.Margin = New-Object System.Windows.Forms.Padding(8, 6, 8, 0); $b.Tag = $ans
  $b.Add_Click({ $script:answer = $this.Tag; $f.Close() })
  return $b
}
if ($OkOnly) {
  $bar.ColumnCount = 1; [void]$bar.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, 100)))
  $okB = New-Btn 'OK' ([System.Drawing.Color]::FromArgb(60, 70, 85)) 'OK'; $bar.Controls.Add($okB, 0, 0); $focusB = $okB
} else {
  $bar.ColumnCount = 2
  [void]$bar.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, 50)))
  [void]$bar.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, 50)))
  $yesB = New-Btn '&YES' ([System.Drawing.Color]::FromArgb(40, 120, 70)) 'Yes'
  $noB  = New-Btn 'NO  /  BLACKOUT' ([System.Drawing.Color]::FromArgb(200, 30, 30)) 'No'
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
if ($player) { try { $player.Stop() } catch { } }
"$($script:answer)" | Set-Content $AnsFile


