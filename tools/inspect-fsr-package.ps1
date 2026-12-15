<#
.SYNOPSIS
    Inventory the selected AMD DX12 folder and the executable folder without
    loading the provider. A report never grants permission to use a DLL.
.DESCRIPTION
    The two required names are for Ray Regeneration. Also list known upscaling
    and frame generation files when present. Compare the signer and hashes to
    the approved bundle separately. This cannot check the ABI or GPU support.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$FsrDirectory,
    [Parameter(Mandatory = $true)][string]$ApplicationDirectory
)

$ErrorActionPreference = 'Stop'

function Get-PackageDirectory {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -Force
    if ($item -isnot [IO.DirectoryInfo] -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Use a regular filesystem directory: $Path"
    }
    return $item
}

function Get-PackageFile {
    param([IO.FileInfo]$Item, [string]$Location)
    $hash = (Get-FileHash -LiteralPath $Item.FullName -Algorithm SHA256).Hash
    $signature = 'Unknown'
    $signer = $null
    $version = $null
    try {
        $info = Get-AuthenticodeSignature -LiteralPath $Item.FullName
        $signature = [string]$info.Status
        $signer = $info.SignerCertificate.Subject
    } catch {
        $signature = 'Unknown'
    }
    try { $version = [Diagnostics.FileVersionInfo]::GetVersionInfo($Item.FullName).FileVersion }
    catch { $version = $null }
    [pscustomobject]@{
        File = $Item.Name
        Location = $Location
        SHA256 = $hash
        Signature = $signature
        Signer = $signer
        FileVersion = $version
    }
}

$selected = Get-PackageDirectory $FsrDirectory
$app = Get-PackageDirectory $ApplicationDirectory
$folders = @($selected)
if ($selected.FullName.TrimEnd('\','/') -ine $app.FullName.TrimEnd('\','/')) {
    $folders += $app
}
$required = @('amd_fidelityfx_loader_dx12.dll', 'amd_fidelityfx_denoiser_dx12.dll')
$known = $required + @('amd_fidelityfx_upscaler_dx12.dll', 'amd_fidelityfx_framegeneration_dx12.dll')
$missing = @()
$conflicts = @()
$files = @()
foreach ($directory in $folders) {
    $inSelection = $directory -eq $selected
    foreach ($name in $known) {
        $path = Join-Path $directory.FullName $name
        if (-not (Test-Path -LiteralPath $path)) {
            if ($inSelection -and $required -contains $name) { $missing += $name }
            continue
        }
        $item = Get-Item -LiteralPath $path -Force
        if ($item -isnot [IO.FileInfo] -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Expected a regular file: $path"
        }
        if (-not $inSelection) { $conflicts += $name }
        $location = if ($inSelection) { 'Selected' } else { 'Application' }
        $files += Get-PackageFile $item $location
    }
}
$status = if ($conflicts.Count) { 'Ambiguous' }
          elseif ($missing.Count) { 'Missing' }
          elseif ($files | Where-Object { $_.Signature -ne 'Valid' }) { 'Review signature' }
          else { 'Review package' }

[pscustomobject]@{
    Status = $status
    FsrDirectory = $selected.FullName
    ApplicationDirectory = $app.FullName
    Missing = [string[]]$missing
    Conflicts = [string[]]$conflicts
    Files = [object[]]$files
    Provider = 'Unqueried'
    EnableRayRegeneration = $false
}
