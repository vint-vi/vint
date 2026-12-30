# Build the PGO runner and the portable WPF launcher. Tests build only their fixture.
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [switch]$Tests,
    [switch]$LauncherOnly,
    [switch]$NoPgo,
    [switch]$Native,
    [switch]$Thin,
    [string]$RunnerCache
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
if (!$OutputDirectory) {
    $OutputDirectory = Join-Path $repo $(if ($Tests) { 'target\launcher-tests' } else { 'target\release' })
}
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$intermediate = Join-Path $repo $(if ($Tests) { 'target\launcher-obj\tests' } else { 'target\launcher-obj\app' })
$null = [IO.Directory]::CreateDirectory($intermediate)
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
$msbuild = if (Get-Command MSBuild.exe -ErrorAction SilentlyContinue) {
    (Get-Command MSBuild.exe).Source
} elseif (Test-Path -LiteralPath $vswhere) {
    & $vswhere -latest -products '*' -requires Microsoft.Component.MSBuild -find MSBuild\Current\Bin\MSBuild.exe | Select-Object -First 1
}
if (!$msbuild) { throw 'Install Visual Studio Build Tools 2022 or later, the .NET desktop workload and .NET Framework 4.8 targeting pack.' }
$parameters = @(
    (Join-Path $repo 'launcher\VintLauncher.csproj'), '/nologo', '/verbosity:minimal', '/nodeReuse:false',
    "/p:LauncherTests=$($Tests.IsPresent)", "/p:BaseIntermediateOutputPath=$intermediate/", "/p:OutputPath=$out/"
)
if (!$Tests -and !$LauncherOnly) {
    $runnerArgs = @('-B', (Join-Path $PSScriptRoot 'build_vint.py'), '--output', $out)
    if ($NoPgo) { $runnerArgs += '--no-pgo' }
    if ($Native) { $runnerArgs += '--native' }
    if ($Thin) { $runnerArgs += '--thin' }
    if ($RunnerCache) { $runnerArgs += @('--cache', $RunnerCache) }
    & python @runnerArgs
    if ($LASTEXITCODE) { throw "Runner build failed with exit code $LASTEXITCODE." }
}
& $msbuild @parameters
if ($LASTEXITCODE) { throw "Launcher build failed with exit code $LASTEXITCODE." }
