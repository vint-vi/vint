# Build the portable WPF launcher and the small vint.exe that older launchers check.
# Tests build only their fixture. tools/build_native.py builds the renderer.
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [switch]$Tests,
    [switch]$LauncherOnly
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
    Push-Location -LiteralPath $repo
    try {
        & cargo build --locked --release -p vint
        if ($LASTEXITCODE) { throw "The vint.exe build failed with exit code $LASTEXITCODE." }
    } finally { Pop-Location }
    $built = Join-Path $repo 'target\release\vint.exe'
    $null = [IO.Directory]::CreateDirectory($out)
    if ((Join-Path $out 'vint.exe') -ne $built) { Copy-Item -LiteralPath $built -Destination $out }
}
& $msbuild @parameters
if ($LASTEXITCODE) { throw "Launcher build failed with exit code $LASTEXITCODE." }
