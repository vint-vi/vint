# Check the distributed desktop entry point.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '..\release'
$shortcut = Get-Content -LiteralPath (Join-Path $root 'Vint Launcher.cmd') -Raw
if ($shortcut -notmatch 'start "" "%~dp0vint-launcher\.exe"' -or $shortcut -match 'powershell|\.ps1') {
    throw 'The shortcut must start only the desktop launcher.'
}
Write-Output 'Desktop shortcut verified.'
