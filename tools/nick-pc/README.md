# Nick's PC operator scripts (Gate 2, Windows)

PowerShell scripts used on Nick's PC for Gate 2 Checklist A/B with the LaserCube on USB.

- `gate2-checklist-b.ps1`: first-light walkthrough. `-Live` for the real run; without it, a keys-OFF dry run. `-AutoConfirm -PreviewLiveText` logs every LIVE pop-up text without showing any.
- `nick-ask.ps1`: one styled top-most pop-up (steel/amber/red border by state, YES vs NO / BLACKOUT, Esc = No). Launch it with a hidden window style: it spends the hidden flag on its console so nothing flashes.
- `nick-guide.ps1`: read-only "what you will see" window.
- `start-checklist-b.ps1`: single-use desktop Start button; works only while `start-button.armed` (UTC expiry) exists and deletes it on launch.
- `gate2-step4-6.ps1`, `gate2-step5-unplug.ps1`: Checklist A steps 4 to 6.
- `sfx/generate_pack.py` regenerates the 10 WAV cues; `sfx/play-sfx.ps1` plays one. The WAVs are not committed.

Paths are hard-coded for Nick's PC (C:\Users\nickt\...).
Status: the no-flash pop-up (this nick-ask.ps1 + hidden Start-Process in the runner) is not yet tested on hardware; it is swapped in on Nick's PC only after live run 5 ends.

