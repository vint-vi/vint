# Check the distributed desktop entry point and the standalone benchmark watcher.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '..\release'
$shortcut = Get-Content -LiteralPath (Join-Path $root 'Vint Launcher.cmd') -Raw
if ($shortcut -notmatch 'start "" "%~dp0vint-launcher\.exe"' -or $shortcut -match 'powershell|\.ps1') {
    throw 'The shortcut must start only the desktop launcher.'
}
$tokens = $issues = $null
$watcher = (Resolve-Path -LiteralPath (Join-Path $root 'bench-watch.ps1')).Path
[void][System.Management.Automation.Language.Parser]::ParseFile($watcher,[ref]$tokens,[ref]$issues)
if ($issues) { throw ($issues -join [Environment]::NewLine) }
Write-Output 'Desktop shortcut and benchmark watcher syntax verified.'
