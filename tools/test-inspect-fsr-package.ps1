# Exercise only local synthetic files. No DLL is loaded, copied or run.
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'inspect-fsr-package.ps1'
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('vint-fsr-check-' + [Guid]::NewGuid().ToString('N'))
$app = Join-Path $testRoot 'Application'
$fsr = Join-Path $app 'Selected [AMD]'
$loader = 'amd_fidelityfx_loader_dx12.dll'
$effect = 'amd_fidelityfx_denoiser_dx12.dll'
function Get-TestInspection {
    param([string]$Selected = $fsr)
    $result = & $script -FsrDirectory $Selected -ApplicationDirectory $app
    if (@($result).Count -ne 1) { throw 'Expected one report' }
    if ($result.Provider -ne 'Unqueried' -or $result.EnableRayRegeneration -ne $false) { throw 'Inspection cannot enable a provider' }
    return $result
}
$paths = @((Join-Path $fsr $loader),(Join-Path $fsr $effect),(Join-Path $app $effect),(Join-Path $app $loader))
try {
    [IO.Directory]::CreateDirectory($fsr) | Out-Null
    $r = Get-TestInspection
    if ($r.Status -ne 'Missing' -or @($r.Missing).Count -ne 2 -or @($r.Files).Count -ne 0) { throw 'Empty selection' }
    [IO.File]::WriteAllText($paths[0], 'synthetic loader only')
    $r = Get-TestInspection
    if ($r.Status -ne 'Missing' -or $r.Missing[0] -ne $effect -or @($r.Files).Count -ne 1) { throw 'Missing effect' }
    [IO.File]::WriteAllText($paths[1], 'synthetic denoiser only')
    $r = Get-TestInspection
    if ($r.Status -ne 'Review signature' -or @($r.Files).Count -ne 2) { throw 'Do not accept a renamed file' }
    foreach ($row in $r.Files) {
        $p = Join-Path $fsr $row.File
        if ($row.SHA256 -ne (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash) { throw 'Hash mismatch' }
        if ($row.Signature -eq 'Valid') { throw 'Expected an unverified signature' }
    }
    [IO.File]::WriteAllText($paths[2], 'synthetic denoiser only')
    $r = Get-TestInspection
    if ($r.Status -ne 'Ambiguous' -or $r.Conflicts[0] -ne $effect) { throw 'Even equal names in both locations need review' }
    [IO.File]::WriteAllText($paths[3], 'alternative')
    $r = Get-TestInspection
    if (@($r.Conflicts).Count -ne 2) { throw 'Missing loader conflict' }
    $r = Get-TestInspection (Join-Path $app '.')
    if (@($r.Conflicts).Count -ne 0 -or @($r.Files).Count -ne 2) { throw 'Same directory counted twice' }
    $rejected = $false
    try { Get-TestInspection (Join-Path $app 'absent') | Out-Null } catch { $rejected = $true }
    if (-not $rejected) { throw 'Unknown directory should fail' }
    if ([IO.File]::ReadAllText($paths[0]) -ne 'synthetic loader only' -or [IO.Directory]::GetFiles($fsr).Count -ne 2) { throw 'Folder changed' }
    Write-Output 'FSR package inventory passed with missing, unsigned and competing files, literal paths and shared folders.'
} finally {
    # Only the four exact temporary files and the now-empty test directories.
    foreach ($file in $paths) { if ([IO.File]::Exists($file)) { [IO.File]::Delete($file) } }
    foreach ($folder in @($fsr,$app,$testRoot)) {
        if ([IO.Directory]::Exists($folder)) { [IO.Directory]::Delete($folder,$false) }
    }
}
