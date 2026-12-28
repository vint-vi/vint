# Offline GUI checks. All files are synthetic and the child-process test runs
# the test assembly itself. No game, network or live saves needed.
[CmdletBinding()]
param([string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$repo = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
if (!$OutputDirectory) {
    $OutputDirectory = Join-Path ([IO.Path]::GetTempPath()) ('VintLauncherTests-' + [guid]::NewGuid().ToString('N'))
}
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
& (Join-Path $PSScriptRoot 'build-launcher.ps1') -Tests
$exe = Join-Path $repo 'target\launcher-tests\vint-launcher-tests.exe'
$lines = @(& $exe $out)
$lines | Write-Output
if ($LASTEXITCODE) { throw "Launcher checks failed with exit code $LASTEXITCODE." }
"UI renders in $out"
