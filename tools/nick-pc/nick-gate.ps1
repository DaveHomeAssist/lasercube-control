[CmdletBinding(PositionalBinding = $false)]
param(
  [string]$Title = 'LaserCube',
  [string[]]$Steps = @(),          # the physical steps, one per item; one item may also hold several split by | (handy from cmd or bash)
  [string]$StepsFile = '',         # or a text file, one step per line (blank lines and lines starting with # are skipped)
  [string]$AnsFile = '',           # written ONCE, after Done: first line "Done", then the time of every snooze
  [string]$LogFile = '',           # one line per event; default: the AnsFile path with a .log extension
  [string]$SfxDir = '',            # WAV pack folder; default: nick-dubstep-sfx\ or sfx\ next to this script, else a system beep
  [string]$Cue = 'riser_wobble',   # one attention sound on the FIRST "good time?" pop-up only; 'none' = silent
  [string]$SnapshotPng = '',       # testing only: render every window state to PNGs named after this path, then exit
  [switch]$FastSnoozeForTest,      # testing only: snoozes last 5 s / 30 s instead of 5 min / 30 min
  [Parameter(ValueFromRemainingArguments = $true)]
  [string[]]$MoreSteps = @()       # -Steps 'A','B' typed in PowerShell reaches -File as separate arguments; the extra ones land here
)
# "Good time?" gate for a chunk of hands-on steps for Nick (power, cables, keys, E-stop, camera placement).
# 1. One pop-up asks "Is now a good time?": Yes, now / Snooze 5 min / Snooze 30 min. A snooze hides it and asks again
#    after the delay, until Yes. Closing the window or Esc = Snooze 5 min (never Yes). The sound plays on the first one only.
# 2. Then ONE pop-up lists every step: Done / Not now (ask in 30 min). Not now snoozes 30 min, then asks from step 1 again.
#    Closing it or Esc = Snooze 5 min, then step 1 again.
# Every answer button has the same neutral colour. Nothing here is red: red is only for a real stop (nick-ask's NO / BLACKOUT).
# Runs until Done, then writes $AnsFile in one go (temp file + rename), so a caller can poll for the file like the runner does.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
# Launched with a hidden console (no flash). Windows applies the launcher's "hidden" flag to the FIRST ShowWindow call,
# so spend it on the console here; the pop-ups then show normally. Same trick as nick-ask.ps1.
Add-Type -Namespace Nick -Name Win -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int n);'
[void][Nick.Win]::ShowWindow([Nick.Win]::GetConsoleWindow(), 0)

$ErrorActionPreference = 'Stop'
$script:ansPath = ''; $script:logPath = ''; $script:player = $null; $script:lastSnooze = ''

function Stamp([datetime]$d) { return $d.ToString('yyyy-MM-dd HH:mm:ss zzz') }
function Write-GateLog([string]$m) {
  if (-not $script:logPath) { return }
  try { Add-Content -LiteralPath $script:logPath -Encoding utf8 -Value ('{0}  {1}' -f (Stamp (Get-Date)), $m) } catch { }
}
function Write-Answer([string[]]$lines) {
  $tmp = $script:ansPath + '.tmp'
  [System.IO.File]::WriteAllLines($tmp, $lines)
  if ([System.IO.File]::Exists($script:ansPath)) { [System.IO.File]::Delete($script:ansPath) }
  [System.IO.File]::Move($tmp, $script:ansPath)   # appears complete, never half-written
}
function Stop-WithError([string]$m) {
  Write-GateLog "ERROR: $m"
  if ($script:ansPath) { try { Write-Answer @("Error: $m") } catch { } }   # so a caller polling for AnsFile does not wait forever
  [Console]::Error.WriteLine("nick-gate.ps1: $m")
  exit 1
}

# ---- paths ----
try {
  if ($AnsFile) {
    $script:ansPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($AnsFile)
    if ($LogFile) { $script:logPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($LogFile) }
    else {
      $script:logPath = [System.IO.Path]::ChangeExtension($script:ansPath, '.log')
      if ($script:logPath -eq $script:ansPath) { $script:logPath = $script:ansPath + '.log' }
    }
    $ansDir = Split-Path -Parent $script:ansPath
    if ($ansDir -and -not (Test-Path -LiteralPath $ansDir)) { New-Item -ItemType Directory -Force -Path $ansDir | Out-Null }
  }
} catch { Stop-WithError ("bad -AnsFile or -LogFile path: {0}" -f $_.Exception.Message) }

# ---- steps ----
$all = New-Object System.Collections.Generic.List[string]
function Add-Step([string]$s) {
  foreach ($p in ($s -split '\|')) {
    $p = ($p.Trim() -replace '^(\d+[.)]|[-*])\s+', '').Trim()   # drop "1." / "-" numbering: the pop-up numbers the steps itself
    if ($p) { $all.Add($p) }
  }
}
$odd = @($MoreSteps | Where-Object { $_ -match '^-[A-Za-z]' })
if ($odd.Count -gt 0) { Stop-WithError ("unknown parameter: {0}" -f ($odd -join ' ')) }
foreach ($s in $Steps) { Add-Step $s }
foreach ($s in $MoreSteps) { Add-Step $s }
if ($StepsFile) {
  if (-not (Test-Path -LiteralPath $StepsFile)) { Stop-WithError "steps file not found: $StepsFile" }
  foreach ($line in (Get-Content -LiteralPath $StepsFile -Encoding UTF8)) { if ($line.Trim().StartsWith('#')) { continue }; Add-Step $line }
}
if ($all.Count -eq 0) { Stop-WithError 'no steps given (use -Steps or -StepsFile)' }
if (-not $SnapshotPng -and -not $script:ansPath) { Stop-WithError '-AnsFile is required' }

# ---- sound: one cue on the first "good time?" pop-up only ----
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
function Invoke-AttentionSound {
  if ($SnapshotPng -or -not $Cue -or $Cue -eq 'none') { return 'none' }
  try {
    $dirs = @()
    if ($SfxDir) { $dirs += $SfxDir } else { $dirs += (Join-Path $PSScriptRoot 'nick-dubstep-sfx'); $dirs += (Join-Path $PSScriptRoot 'sfx') }
    $file = $sfxMap[$Cue]
    if ($file) {
      foreach ($d in $dirs) {
        $wav = Join-Path $d $file
        if (Test-Path -LiteralPath $wav) { $script:player = New-Object System.Media.SoundPlayer $wav; $script:player.Play(); return "$Cue ($wav)" }   # non-blocking
      }
    }
    [System.Media.SystemSounds]::Exclamation.Play(); [console]::Beep(880,250); [console]::Beep(1175,250); [console]::Beep(880,250); [console]::Beep(1175,250)
    return 'system beep (no WAV found)'
  } catch { return 'none (sound failed)' }
}

# ---- look: same dark panel, steel border and fonts as nick-ask.ps1 ----
function Get-Font([float]$size, [System.Drawing.FontStyle]$style = [System.Drawing.FontStyle]::Regular) {
  foreach ($n in 'Bahnschrift SemiCondensed', 'Bahnschrift', 'Segoe UI') {
    $fo = New-Object System.Drawing.Font($n, $size, $style)
    if ($fo.Name -eq $n) { return $fo }
  }
  return New-Object System.Drawing.Font('Segoe UI', $size, $style)
}
$bold = [System.Drawing.FontStyle]::Bold
$bg = [System.Drawing.Color]::FromArgb(14, 15, 18); $fg = [System.Drawing.Color]::FromArgb(236, 238, 242); $dim = [System.Drawing.Color]::FromArgb(170, 176, 188)
$steel = [System.Drawing.Color]::FromArgb(110, 140, 170)       # border + header: nick-ask's dark/safe colour
$btnBack = [System.Drawing.Color]::FromArgb(60, 70, 85)        # ONE neutral colour for every answer (nick-ask's OK button)
$btnHover = [System.Drawing.Color]::FromArgb(80, 94, 112)

function New-NickForm {
  param([string]$Header, [string]$Big, [float]$BigSize, [string]$BigAlign, [string]$Small, [bool]$SmallLeft, [object[]]$Buttons, [string]$SafeAnswer, [int]$Height)
  $f = New-Object System.Windows.Forms.Form
  $f.Text = $Title; $f.TopMost = $true; $f.StartPosition = 'CenterScreen'
  $f.FormBorderStyle = 'FixedDialog'; $f.MaximizeBox = $false; $f.MinimizeBox = $false
  $f.ClientSize = New-Object System.Drawing.Size(900, $Height)
  $f.BackColor = $steel; $f.Padding = New-Object System.Windows.Forms.Padding(12)   # thick border
  $f.KeyPreview = $true

  $inner = New-Object System.Windows.Forms.TableLayoutPanel
  $inner.Dock = 'Fill'; $inner.BackColor = $bg; $inner.ColumnCount = 1; $inner.RowCount = 4
  $inner.Padding = New-Object System.Windows.Forms.Padding(24, 18, 24, 18)
  [void]$inner.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, 100)))
  [void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::AutoSize)))
  [void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Percent, 100)))
  [void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::AutoSize)))
  [void]$inner.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Absolute, 96)))
  $f.Controls.Add($inner)

  $hd = New-Object System.Windows.Forms.Label
  $hd.AutoSize = $true; $hd.MaximumSize = New-Object System.Drawing.Size(840, 0)
  $hd.Text = $Header; $hd.ForeColor = $steel; $hd.Font = Get-Font 15 $bold
  $hd.Margin = New-Object System.Windows.Forms.Padding(0, 0, 0, 12)
  $inner.Controls.Add($hd, 0, 0)

  $bl = New-Object System.Windows.Forms.Label
  $bl.Dock = 'Fill'; $bl.Text = $Big; $bl.ForeColor = $fg; $bl.TextAlign = $BigAlign; $bl.Font = Get-Font $BigSize $bold
  $inner.Controls.Add($bl, 0, 1)

  $sl = New-Object System.Windows.Forms.Label
  $sl.AutoSize = $true; $sl.MaximumSize = New-Object System.Drawing.Size(840, 0)
  $sl.Text = $Small; $sl.ForeColor = $dim; $sl.Font = Get-Font 16
  $sl.Margin = New-Object System.Windows.Forms.Padding(0, 6, 0, 12)
  if ($SmallLeft) { $sl.Anchor = 'Left' } else { $sl.Anchor = 'None'; $sl.TextAlign = 'MiddleCenter' }
  $inner.Controls.Add($sl, 0, 2)

  $bar = New-Object System.Windows.Forms.TableLayoutPanel
  $bar.Dock = 'Fill'; $bar.RowCount = 1; $bar.ColumnCount = $Buttons.Count; $bar.BackColor = $bg; $bar.Margin = New-Object System.Windows.Forms.Padding(0)
  [void]$bar.RowStyles.Add((New-Object System.Windows.Forms.RowStyle([System.Windows.Forms.SizeType]::Percent, 100)))
  $safe = $null
  for ($i = 0; $i -lt $Buttons.Count; $i++) {
    [void]$bar.ColumnStyles.Add((New-Object System.Windows.Forms.ColumnStyle([System.Windows.Forms.SizeType]::Percent, (100.0 / $Buttons.Count))))
    $b = New-Object System.Windows.Forms.Button
    $b.Text = $Buttons[$i].Text; $b.Tag = $Buttons[$i].Answer
    $b.Dock = 'Fill'; $b.FlatStyle = 'Flat'; $b.FlatAppearance.BorderSize = 0; $b.FlatAppearance.MouseOverBackColor = $btnHover
    $b.BackColor = $btnBack; $b.ForeColor = [System.Drawing.Color]::White; $b.Font = Get-Font 20 $bold
    $b.Margin = New-Object System.Windows.Forms.Padding(8, 6, 8, 0)
    $b.Add_Click({ $frm = $this.FindForm(); $frm.Tag = [string]$this.Tag; $frm.Close() })
    $bar.Controls.Add($b, $i, 0)
    if ($Buttons[$i].Answer -eq $SafeAnswer) { $safe = $b }
  }
  $inner.Controls.Add($bar, 0, 3)
  # Focus starts on the safe button, so a stray Enter or Space never answers "Yes, now" or "Done".
  if ($safe) { $f.ActiveControl = $safe }

  # Esc, Alt+F4 or the X close the window without an answer: the caller treats that as Snooze 5 min.
  $f.Add_KeyDown({ if ($_.KeyCode -eq [System.Windows.Forms.Keys]::Escape) { $_.Handled = $true; $this.Close() } })
  $f.Add_Shown({ $this.Activate(); if ($this.ActiveControl) { [void]$this.ActiveControl.Focus() } })
  return $f
}

function New-GateForm([int]$Round, [string]$SnoozedAt) {
  $n = $all.Count
  if ($n -eq 1) { $what = "You're needed at the laser for 1 step." } else { $what = "You're needed at the laser for $n steps." }
  if ($Round -gt 1 -and $SnoozedAt) { $what += "`nAsking again (you snoozed at $SnoozedAt)." }
  $p = @{
    Header = $Title; Big = 'Is now a good time?'; BigSize = 34; BigAlign = 'MiddleCenter'; Small = $what; SmallLeft = $false
    Buttons = @(@{ Text = 'Yes, now'; Answer = 'Yes' }, @{ Text = 'Snooze 5 min'; Answer = 'Snooze5' }, @{ Text = 'Snooze 30 min'; Answer = 'Snooze30' })
    SafeAnswer = 'Snooze5'; Height = 460
  }
  return (New-NickForm @p)
}

# Biggest font (and a blank line between steps if it still fits) that shows every step without clipping.
function Get-StepsLayout($items) {
  foreach ($size in 24, 21, 19, 17, 15, 13) {
    $cpl = [math]::Floor(820 / ($size * 0.70))   # rough characters per line
    $cap = [math]::Floor(370 / ($size * 1.70))   # rough lines that fit
    foreach ($gap in 2, 1) {
      $rows = ($items.Count - 1) * ($gap - 1)
      foreach ($s in $items) { $rows += [math]::Ceiling(($s.Length + 4) / $cpl) }
      if ($rows -le $cap) { return @($size, $gap) }
    }
  }
  return @(13, 1)
}

function New-StepsForm {
  $n = $all.Count
  $lay = Get-StepsLayout $all
  $lines = New-Object System.Collections.Generic.List[string]
  for ($i = 0; $i -lt $n; $i++) { $lines.Add(('{0}.  {1}' -f ($i + 1), $all[$i])) }
  if ($lay[1] -eq 2) { $sep = "`n`n" } else { $sep = "`n" }
  if ($n -eq 1) { $hdr = "$Title  -  1 step to do now"; $small = 'Click Done when it is done.' }
  elseif ($n -eq 2) { $hdr = "$Title  -  2 steps to do now"; $small = 'Click Done when both are done.' }
  else { $hdr = "$Title  -  $n steps to do now"; $small = "Click Done when all $n are done." }
  $p = @{
    Header = $hdr; Big = ($lines -join $sep); BigSize = $lay[0]; BigAlign = 'MiddleLeft'; Small = $small; SmallLeft = $true
    Buttons = @(@{ Text = 'Done'; Answer = 'Done' }, @{ Text = 'Not now (ask in 30 min)'; Answer = 'NotNow' })
    SafeAnswer = 'NotNow'; Height = 620
  }
  return (New-NickForm @p)
}

function Show-NickForm($f) {
  [void]$f.ShowDialog()
  $r = [string]$f.Tag; $f.Dispose()
  if ($r) { return $r }
  return 'Closed'
}

function Save-Snapshot($f, [string]$path) {
  $f.Show(); for ($i = 0; $i -lt 5; $i++) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 80 }
  $bmp = New-Object System.Drawing.Bitmap($f.Width, $f.Height); $f.DrawToBitmap($bmp, (New-Object System.Drawing.Rectangle(0, 0, $f.Width, $f.Height)))
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose(); $f.Close(); $f.Dispose()
  Write-Output $path
}

# Hides every pop-up for the snooze, then returns so the loop asks "good time?" again.
function Wait-Snooze([int]$Minutes, [string]$Why) {
  $now = Get-Date
  if ($FastSnoozeForTest) { $until = $now.AddSeconds($Minutes); $unit = 's (test)' } else { $until = $now.AddMinutes($Minutes); $unit = 'min' }
  $snoozes.Add(('snoozed  {0}  {1} {2}  {3}' -f (Stamp $now), $Minutes, $unit, $Why))
  Write-GateLog ('{0}: snooze {1} {2}, asking again at {3}' -f $Why, $Minutes, $unit, $until.ToString('HH:mm:ss'))
  while ((Get-Date) -lt $until) { Start-Sleep -Seconds 1 }
  $script:lastSnooze = $now.ToString('HH:mm')
}

# ---- testing: render each window state and exit ----
if ($SnapshotPng) {
  try {
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($SnapshotPng)
    $dir = [System.IO.Path]::GetDirectoryName($full); $stem = [System.IO.Path]::GetFileNameWithoutExtension($full)
    if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    Save-Snapshot (New-GateForm -Round 1 -SnoozedAt '') (Join-Path $dir "$stem-1-gate.png")
    $hhmm = (Get-Date).ToString('HH:mm')
    Save-Snapshot (New-GateForm -Round 2 -SnoozedAt $hhmm) (Join-Path $dir "$stem-2-gate-again.png")
    Save-Snapshot (New-StepsForm) (Join-Path $dir "$stem-3-steps.png")
  } catch { Stop-WithError ("snapshot failed: {0}" -f $_.Exception.Message) }
  exit 0
}

# ---- the gate ----
try {
  if ([System.IO.File]::Exists($script:ansPath)) { [System.IO.File]::Delete($script:ansPath) }   # never leave an old answer for the caller to find
  $snoozes = New-Object System.Collections.Generic.List[string]
  $started = Get-Date; $yesAt = $started
  $testNote = ''; if ($FastSnoozeForTest) { $testNote = '  [FastSnoozeForTest: snoozes count seconds, not minutes]' }
  Write-GateLog ('start: {0} step(s): {1}{2}' -f $all.Count, ($all -join ' | '), $testNote)
  $round = 0
  while ($true) {
    $round++
    $sound = 'none'
    if ($round -eq 1) { $sound = Invoke-AttentionSound }
    Write-GateLog ('asked "Is now a good time?" (ask {0}, sound: {1})' -f $round, $sound)
    $a = Show-NickForm (New-GateForm -Round $round -SnoozedAt $script:lastSnooze)
    if ($script:player) { try { $script:player.Stop() } catch { }; $script:player = $null }
    if ($a -eq 'Snooze5') { Wait-Snooze 5 'Snooze 5 min button'; continue }
    if ($a -eq 'Snooze30') { Wait-Snooze 30 'Snooze 30 min button'; continue }
    if ($a -ne 'Yes') { Wait-Snooze 5 'closed the good-time pop-up'; continue }
    $yesAt = Get-Date
    Write-GateLog 'Yes, now: showing the steps'
    $s = Show-NickForm (New-StepsForm)
    if ($s -eq 'Done') { Write-GateLog 'Done'; break }
    if ($s -eq 'NotNow') { Wait-Snooze 30 'Not now on the steps pop-up'; continue }
    Wait-Snooze 5 'closed the steps pop-up'
  }
  $out = New-Object System.Collections.Generic.List[string]
  $out.Add('Done')
  $out.Add('started  ' + (Stamp $started))
  foreach ($x in $snoozes) { $out.Add($x) }
  $out.Add('yes-now  ' + (Stamp $yesAt))
  $out.Add('done     ' + (Stamp (Get-Date)))
  Write-Answer $out.ToArray()
  Write-GateLog ('answer written: {0} ({1} snooze(s))' -f $script:ansPath, $snoozes.Count)
} catch { Stop-WithError ("failed: {0}" -f $_.Exception.Message) }
exit 0
