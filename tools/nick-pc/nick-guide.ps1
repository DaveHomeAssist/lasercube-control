# Read-only guide window for Nick during Checklist B. Not top-most, so the test pop-ups always stay in front.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$t = @"
WHAT YOU WILL SEE  (keep this window open - it does nothing by itself)

BEFORE ANY LIGHT: keys ON, E-stop pulled OUT, then wait for the white light on
the E-stop box to flash twice and press GREEN ONCE. Do it again after every E-stop press or USB unplug.

The light comes ON 5 times and goes DARK 5 times.
It never comes ON until you click YES.

1. ON at 10%  (dim grid)
   YOU press the E-stop  ->  DARK.
   Release the E-stop: it must STAY DARK. Then press GREEN once after the white light flashes twice.

2. ON at 10%
   The COMPUTER cuts it about 2 s after you click  ->  DARK.

3. ON at 10%
   YOU pull the USB cable  ->  DARK.
   Plug it back in: it must STAY DARK.

4. ON at 10%
   The COMPUTER goes silent on purpose  ->  DARK about 1.5 s after the music hit.

5. ON at 10%, and it STAYS ON:
   - the grid shrinks, then grows back (still 10%)
   - brighter: 15%  ->  20%  ->  25%   (you click YES before each one)
   Then DARK for good. Turn BOTH keys OFF and press the E-stop in.

IF YOU EVER SEE LIGHT WHEN A POP-UP SAYS "LIGHT EXPECTED RIGHT NOW: NO":
HIT THE E-STOP AND CLICK NO.
"@
$f = New-Object System.Windows.Forms.Form
$f.Text = 'LaserCube test - what you will see (guide only)'
$f.TopMost = $false
$f.StartPosition = 'Manual'; $f.Location = New-Object System.Drawing.Point(20, 20)
$f.Size = New-Object System.Drawing.Size(620, 640)
$l = New-Object System.Windows.Forms.Label
$l.Text = $t; $l.Dock = 'Fill'; $l.Padding = New-Object System.Windows.Forms.Padding(12)
$l.Font = New-Object System.Drawing.Font('Consolas', 11)
$f.Controls.Add($l)
[void]$f.ShowDialog()
