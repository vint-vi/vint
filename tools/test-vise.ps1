# Offline setup, upgrade and disable checks. Never execute runner or plugin code.
[CmdletBinding()]
param([string]$Package, [string]$OutputDirectory = [IO.Path]::GetTempPath())
$ErrorActionPreference = 'Stop'
$repo = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
$release = if ($Package) { (Resolve-Path -LiteralPath $Package).Path } else { Join-Path $repo 'release' }
$desktop = if ($Package) { Join-Path $release 'vint-launcher.exe' } else { Join-Path $repo 'target\release\vint-launcher.exe' }
$Root = Join-Path ([IO.Path]::GetFullPath($OutputDirectory)) ('VINT VISE test ' + [guid]::NewGuid().ToString('N'))
$Bin = Join-Path $Root 'bin'
$null = [IO.Directory]::CreateDirectory($Bin)
$null = [IO.Directory]::CreateDirectory((Join-Path $Root 'addons'))
$null = [IO.Directory]::CreateDirectory((Join-Path $Root 'vise-scripts'))
$null = [IO.Directory]::CreateDirectory((Join-Path $Root 'vise\plugins'))
$zip = Join-Path $Root 'addons\VISE-0.5.0.zip'
$seed = Join-Path $Root 'vise-scripts\nofilter.luau'
Copy-Item -LiteralPath (Join-Path $release 'addons\VISE-0.5.0.zip') -Destination $zip
Copy-Item -LiteralPath (Join-Path $release 'vise-scripts\nofilter.luau') -Destination $seed
Copy-Item -LiteralPath $desktop -Destination (Join-Path $Root 'vint-launcher.exe')
[IO.File]::WriteAllText((Join-Path $Root 'vise\plugins\hello.asi'), 'inert extra / earlier Vint release')
[void][Reflection.Assembly]::LoadFrom((Join-Path $Root 'vint-launcher.exe'))
function Set-Vise([bool]$Enabled) {
    [void][Vint.Launcher.Vise]::Configure($Root,$Enabled)
    return $true
}
function Assert-Vise([bool]$Ok, [string]$Label) {
    if (-not $Ok) { throw "Failed VISE check $Label" }
}
function Assert-ViseRefusal([string]$message) {
    try { [void][Vint.Launcher.Vise]::Configure($Root,$true) }
    catch {
        if ($_.Exception.GetBaseException().Message -like "*$message*") { return }
        throw
    }
    throw "Expected setup to fail for $message"
}

Assert-Vise (Set-Vise $false) 'desktop off'
Assert-Vise (-not (Test-Path -LiteralPath "$Bin\xinput1_4.dll")) 'fresh install has no active loader'
Assert-Vise (Set-Vise $true) 'desktop on'
foreach ($item in 'ViceHook.dll','vise_core.dll','xinput1_4.dll','vise-bundle.json','vise.ini','plugins\vise-menu.asi',
    'plugins\vise-luau.asi','plugins\vise-vfs.asi','scripts\lib\vise_helpers.luau','profiles\1.0.2.1.json',
    'profiles\natives.1.0.2.1.json','licenses\VISE.txt','licenses\Luau.txt','mods\stream\README.txt') {
    Assert-Vise (Test-Path -LiteralPath (Join-Path $Bin $item) -PathType Leaf) $item
}
foreach ($item in 'plugins\hello.asi','plugins\vise-mnk.asi','scripts\examples','scripts\reminder.luau','scripts\vise_trainer.luau') {
    Assert-Vise (-not (Test-Path -LiteralPath (Join-Path $Bin $item))) "excluded $item"
}
$scriptPath = "$Bin\scripts\nofilter.luau"
Assert-Vise ((Get-FileHash -LiteralPath $scriptPath).Hash -eq (Get-FileHash -LiteralPath $seed).Hash) 'original No Filter'
Assert-Vise ([IO.File]::ReadAllText("$Bin\vise.ini").Contains('enable_overlay = true')) 'overlay default'
foreach ($item in 'scripts\nofilter.luau','scripts\user.luau','plugins\user.asi','vise.ini','mods\stream\custom.txt') {
    [IO.File]::WriteAllText((Join-Path $Bin $item),'personal')
}
[void][Vint.Launcher.Vise]::Configure($Root,$false)
Assert-Vise (-not ((Test-Path -LiteralPath "$Bin\xinput1_4.dll") -or (Test-Path -LiteralPath "$Bin\vise_core.dll"))) 'disable'
[IO.File]::Delete("$Bin\ViceHook.dll")
[void][Vint.Launcher.Vise]::Configure($Root,$true)
Assert-Vise (Test-Path -LiteralPath "$Bin\ViceHook.dll") 'missing ViceHook repaired'
foreach ($item in 'scripts\nofilter.luau','scripts\user.luau','plugins\user.asi','vise.ini','mods\stream\custom.txt') {
    Assert-Vise ([IO.File]::ReadAllText((Join-Path $Bin $item)) -ceq 'personal') "preserved $item"
}
[IO.File]::Move($scriptPath, "$scriptPath.off")
Assert-Vise (Set-Vise $true) 'repeat setup'
Assert-Vise (-not (Test-Path -LiteralPath $scriptPath)) 'respect disabled No Filter'
$menu = "$Bin\plugins\vise-menu.asi"
$null = [IO.Directory]::CreateDirectory("$Bin\plugins\.disabled")
[IO.File]::Move($menu, "$Bin\plugins\.disabled\vise-menu.asi")
Assert-Vise (Set-Vise $true) 'setup with the menu off'
Assert-Vise (-not (Test-Path -LiteralPath $menu)) 'respect disabled VISE menu'
[IO.File]::Move("$Bin\plugins\.disabled\vise-menu.asi", $menu)
Assert-Vise (Set-Vise $true) 'setup with the menu on again'
Assert-Vise (Set-Vise $false) 'disable again'
[IO.File]::WriteAllText("$Bin\xinput1_4.dll",'unrelated')
Assert-ViseRefusal 'existing file'
Assert-Vise (Set-Vise $false) 'unrelated input library'
Assert-Vise ([IO.File]::ReadAllText("$Bin\xinput1_4.dll") -ceq 'unrelated') 'unrelated file preserved'
[IO.File]::Delete("$Bin\xinput1_4.dll")
[IO.File]::AppendAllText($seed,'changed')
Assert-ViseRefusal 'SHA-256 mismatch'
Copy-Item -LiteralPath (Join-Path $release 'vise-scripts\nofilter.luau') -Destination $seed -Force
[IO.File]::AppendAllText($zip,'changed')
Assert-ViseRefusal 'SHA-256 mismatch'
Assert-Vise (-not (Test-Path -LiteralPath "$Bin\xinput1_4.dll")) 'no partial activation'
Write-Output 'PASS. VISE desktop setup, package digests, upgrade, disable, user file preservation and collision checks.'
