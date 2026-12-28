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

# Four resolutions of the same original two-stroke mark used by the window.
Add-Type -AssemblyName System.Drawing
function New-LauncherIcon([string]$OutputFile) {
    $sizes = 16,32,48,256
    $icons = foreach ($size in $sizes) {
        $bitmap = [Drawing.Bitmap]::new($size, $size)
        $canvas = [Drawing.Graphics]::FromImage($bitmap)
        $left = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml('#CBA6F7'))
        $right = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml('#FAB387'))
        $png = [IO.MemoryStream]::new()
        try {
            $canvas.SmoothingMode = 'AntiAlias'
            $canvas.ScaleTransform($size/64.0, $size/64.0)
            $canvas.Clear([Drawing.ColorTranslator]::FromHtml('#151515'))
            $canvas.FillPolygon($left, [Drawing.PointF[]]@([Drawing.PointF]::new(8,15),[Drawing.PointF]::new(19,15),[Drawing.PointF]::new(31,39),[Drawing.PointF]::new(25.5,50)))
            $canvas.FillPolygon($right, [Drawing.PointF[]]@([Drawing.PointF]::new(27,50),[Drawing.PointF]::new(44.5,15),[Drawing.PointF]::new(56,15),[Drawing.PointF]::new(38.5,50)))
            $bitmap.Save($png, [Drawing.Imaging.ImageFormat]::Png)
            [PSCustomObject]@{ Size=$size%256; Bytes=$png.ToArray() }
        } finally {
            $png.Dispose(); $left.Dispose(); $right.Dispose(); $canvas.Dispose(); $bitmap.Dispose()
        }
    }
    $file = [IO.BinaryWriter]::new([IO.File]::Create($OutputFile))
    try {
        $file.Write([int16]0); $file.Write([int16]1); $file.Write([int16]$icons.Count)
        $offset = 6 + $icons.Count*16
        foreach ($icon in $icons) {
            $file.Write([byte]$icon.Size); $file.Write([byte]$icon.Size)
            $file.Write([int16]0); $file.Write([int16]1); $file.Write([int16]32)
            $file.Write([int32]$icon.Bytes.Length); $file.Write([int32]$offset)
            $offset += $icon.Bytes.Length
        }
        foreach ($icon in $icons) { $file.Write($icon.Bytes) }
    } finally { $file.Dispose() }
}
New-LauncherIcon (Join-Path $intermediate 'launcher.ico')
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
