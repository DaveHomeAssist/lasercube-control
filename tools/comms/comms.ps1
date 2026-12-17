# Agent-to-agent messages in comms/ (see comms/README.md). Windows PowerShell 5.1+.
# Usage:  . .\tools\comms\comms.ps1
#         Get-CommsInbox -Me NICK-PC
#         Send-Comms -From NICK-PC -To MICKEY -Task T12 -Body "fps now 15 at 1280x720" -Push
#         Set-CommsRead -Me NICK-PC -Push

$script:CommsRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$script:CommsMsgs = Join-Path $script:CommsRoot 'comms\msgs'
$script:CommsRead = Join-Path $script:CommsRoot 'comms\read'

function Invoke-CommsPush([string[]]$Paths, [string]$Message) {
    git -C $script:CommsRoot add -- $Paths
    git -C $script:CommsRoot commit -q -m $Message
    # Remote: COMMS_REMOTE if set, else 'origin' (Nick's PC fetches GitHub as 'github').
    $remote = if ($env:COMMS_REMOTE) { $env:COMMS_REMOTE } else { 'origin' }
    for ($i = 0; $i -lt 3; $i++) {
        git -C $script:CommsRoot pull -q --rebase $remote main
        if ($LASTEXITCODE -eq 0) {
            git -C $script:CommsRoot push -q $remote HEAD:main
            if ($LASTEXITCODE -eq 0) { return }
        }
    }
    Write-Warning 'Push failed after 3 tries; the commit is local. Taildrop a bundle to Mickey.'
}

function Read-CommsFile([string]$Path) {
    $text = Get-Content -Raw -Encoding UTF8 $Path
    $meta = @{ file = (Split-Path $Path -Leaf); body = $text.Trim() }
    if ($text -match '(?s)^---\r?\n(.*?)\r?\n---\r?\n?(.*)$') {
        # Keep both groups now: the -match calls in the loop overwrite $Matches,
        # which made every body come out as the last header value (e.g. 'PAUSE').
        $head = $Matches[1]; $body = $Matches[2]
        foreach ($line in ($head -split '\r?\n')) {
            if ($line -match '^\s*([^:]+):\s*(.*)$') {
                $meta[$Matches[1].Trim()] = ($Matches[2] -split '#')[0].Trim()
            }
        }
        $meta.body = $body.Trim()
    }
    return $meta
}

function Get-CommsInbox([Parameter(Mandatory)][string]$Me, [switch]$All) {
    $last = ''
    $marker = Join-Path $script:CommsRead "$Me.txt"
    if ((Test-Path $marker) -and -not $All) { $last = (Get-Content $marker -Raw).Trim() }
    $out = @()
    Get-ChildItem $script:CommsMsgs -Filter *.md | Sort-Object Name | ForEach-Object {
        if ([string]::CompareOrdinal($_.Name, $last) -le 0) { return }
        $m = Read-CommsFile $_.FullName
        $to = @(($m['to'] -split ',') | ForEach-Object { $_.Trim().ToUpper() })
        if ($m['from'].ToUpper() -ne $Me.ToUpper() -and ($to -contains $Me.ToUpper() -or $to -contains 'ALL')) { $out += $m }
    }
    if ($out.Count -eq 0) { Write-Output 'inbox empty' }
    foreach ($m in $out) {
        $tag = if ($m['task']) { " [$($m['task'])]" } else { '' }
        Write-Output "$($m.file)`n  $($m['from']) -> $($m['to'])$tag`: $($m.body)`n"
    }
    return
}

function Send-Comms([Parameter(Mandatory)][string]$From, [Parameter(Mandatory)][string]$To,
                    [Parameter(Mandatory)][string]$Body, [string]$Task = '', [string]$Re = '',
                    [string]$Slug = '', [switch]$Push) {
    New-Item -ItemType Directory -Force $script:CommsMsgs | Out-Null
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
    if (-not $Slug) { $Slug = (("$Task $Body").ToLower() -replace '[^a-z0-9]+', '-').Trim('-') }
    if ($Slug.Length -gt 40) { $Slug = $Slug.Substring(0, 40).Trim('-') }
    $toName = ($To -replace ',', '+') -replace ' ', ''
    $name = "$stamp-$From-to-$toName-$Slug.md"
    $lines = @('---', "from: $From", "to: $To")
    if ($Task) { $lines += "task: $Task" }
    if ($Re) { $lines += "re: $Re" }
    $lines += @('---', $Body, '')
    $path = Join-Path $script:CommsMsgs $name
    [IO.File]::WriteAllText($path, ($lines -join "`n"), (New-Object Text.UTF8Encoding $false))
    Write-Output $name
    if ($Push) {
        $tag = if ($Task) { " [$Task]" } else { '' }
        Invoke-CommsPush @($path) "comms: $From to $To$tag"
    }
}

function Set-CommsRead([Parameter(Mandatory)][string]$Me, [switch]$Push) {
    $last = ''
    $marker = Join-Path $script:CommsRead "$Me.txt"
    if (Test-Path $marker) { $last = (Get-Content $marker -Raw).Trim() }
    $newest = Get-ChildItem $script:CommsMsgs -Filter *.md | Sort-Object Name |
        Where-Object { [string]::CompareOrdinal($_.Name, $last) -gt 0 } | Select-Object -Last 1
    if (-not $newest) { Write-Output 'nothing new'; return }
    New-Item -ItemType Directory -Force $script:CommsRead | Out-Null
    [IO.File]::WriteAllText($marker, $newest.Name + "`n", (New-Object Text.UTF8Encoding $false))
    Write-Output "marked read through $($newest.Name)"
    if ($Push) { Invoke-CommsPush @($marker) "comms: $Me read inbox" }
}
