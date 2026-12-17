# PowerShell lint (T74)

Nick's PC runs Windows PowerShell 5.1, so every `tools/**/*.ps1` must work there. CI (`powershell-lint` job in `.github/workflows/ci.yml`, Windows runner) fails the push when:

| Check | Runs under | Catches |
|---|---|---|
| `Invoke-PsLint.ps1 -ParseOnly` | Windows PowerShell 5.1 | anything 5.1 cannot parse |
| `Invoke-PsLint.ps1` (PSScriptAnalyzer 1.23.0, `PSScriptAnalyzerSettings.psd1`) | PowerShell 7 | 7-only syntax (`??`, ternary, `&&`), 7-only commands and parameters (`ForEach-Object -Parallel`), types and methods missing on 5.1, cmdlet aliases, assignments to automatic variables, `$x -eq $null` comparisons |

Run it locally with PSScriptAnalyzer installed:

```powershell
./tools/lint/Invoke-PsLint.ps1
```

Types a script loads itself with `Add-Type` (WinForms, WindowsRuntime) are listed under `IgnoreTypes` in the settings file. Add a new one there only when the script really loads it.
