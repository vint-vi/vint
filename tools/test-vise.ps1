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
$zip = Join-Path $Root 'addons\VISE-1.2.2.zip'
$seed = Join-Path $Root 'vise-scripts\nofilter.luau'
Copy-Item -LiteralPath (Join-Path $release 'addons\VISE-1.2.2.zip') -Destination $zip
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
    'profiles\natives.1.0.2.1.json','plugins\vise-textures.asi','plugins\locales\README.txt','ViceHook.ini','licenses\VISE.txt','licenses\Luau.txt','mods\stream\README.txt') {
    Assert-Vise (Test-Path -LiteralPath (Join-Path $Bin $item) -PathType Leaf) $item
}
foreach ($item in 'plugins\hello.asi','plugins\vise-mnk.asi','scripts\examples','scripts\reminder.luau','scripts\vise_trainer.luau') {
    Assert-Vise (-not (Test-Path -LiteralPath (Join-Path $Bin $item))) "excluded $item"
}
$scriptPath = "$Bin\scripts\nofilter.luau"
Assert-Vise ((Get-FileHash -LiteralPath $scriptPath).Hash -eq (Get-FileHash -LiteralPath $seed).Hash) 'original No Filter'
Assert-Vise ([IO.File]::ReadAllText("$Bin\vise.ini") -match '(?m)^enable_overlay = true\r?$') 'overlay default'
Assert-Vise ([IO.File]::ReadAllText("$Bin\vise.ini") -match '(?m)^update_reminder = false\r?$') 'no online version check'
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
$any = [Reflection.BindingFlags]'Instance,Static,Public,NonPublic'
$launcher = [Vint.Launcher.Vise].Assembly
Assert-Vise (-not (Test-Path -LiteralPath "$Bin\plugins\Kerosene.asi")) 'Kerosene starts off'
$kerosene = [byte[]][Vint.Launcher.Vise].GetMethod('Kerosene', $any).Invoke($null, [object[]]@([string]$Root))
# These inert files must not depend on what the PC is running.
$launcher.GetType('Vint.Launcher.Mods').GetField('GameRunning', $any).SetValue($null, [Func[bool]]{ $false })
$mods = [Activator]::CreateInstance($launcher.GetType('Vint.Launcher.Mods'), $any, $null, [object[]]@([string]$Root), $null)
[void]$mods.GetType().GetMethod('AddKerosene', $any, $null, @([IO.Stream]), $null).Invoke($mods, [object[]]@([IO.MemoryStream]::new($kerosene)))
foreach ($item in 'plugins\Kerosene.asi','plugins\Kerosene\vehicles.txt','licenses\Kerosene.txt') {
    Assert-Vise (Test-Path -LiteralPath (Join-Path $Bin $item) -PathType Leaf) $item
}
Assert-Vise ([IO.File]::ReadAllText("$Bin\plugins\Kerosene\settings.ini").Contains('update_check=0')) 'Kerosene update check off'
Assert-Vise (Set-Vise $true) 'setup with Kerosene'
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

# Upgrade a package set up by an earlier VINT, which carried VISE 0.5.0. The old archive stays in Git history.
$old = Join-Path $Root 'VISE-0.5.0.zip'
& cmd.exe /d /c "git -C `"$repo`" cat-file blob dc191610272eb88087288076ade5d3ce1d1e45268c2468a449bb32aada5d9f0d > `"$old`" 2>nul"
if ($LASTEXITCODE -ne 0) {
    Write-Output 'PASS, except the 0.5.0 upgrade check. It needs the full Git history.'
    return
}
Copy-Item -LiteralPath (Join-Path $release 'addons\VISE-1.2.2.zip') -Destination $zip -Force
Add-Type -AssemblyName System.IO.Compression.FileSystem
$tree = Join-Path $Root 'old'
[IO.Compression.ZipFile]::ExtractToDirectory($old, $tree)
$tree = Join-Path $tree 'VISE-Runner-Bundle-0.5.0-windows-x64'
$installed = 'ViceHook.dll','vise_core.dll','xinput1_4.dll','vise-bundle.json','plugins\vise-luau.asi','plugins\vise-menu.asi','plugins\vise-vfs.asi','profiles','scripts\lib','licenses','mods'
function Reset-Old {
    Remove-Item -LiteralPath $Bin -Recurse -Force
    foreach ($item in $installed) {
        $null = [IO.Directory]::CreateDirectory((Split-Path (Join-Path $Bin $item)))
        Copy-Item -LiteralPath (Join-Path $tree $item) -Destination (Join-Path $Bin $item) -Recurse
    }
    [IO.File]::WriteAllText("$Bin\vise.ini", "[vise]`r`nenable_overlay = true`r`ntick_hz = 30`r`n")
    [IO.File]::WriteAllText("$Bin\scripts\nofilter.luau", 'personal')
}
function Get-Tree {
    (Get-ChildItem -LiteralPath $Bin -Recurse -File | Sort-Object FullName | ForEach-Object { $_.FullName + (Get-FileHash -LiteralPath $_.FullName).Hash }) -join '|'
}
Reset-Old
Assert-Vise (Set-Vise $false) 'switch 0.5.0 off'
Assert-Vise (-not ((Test-Path -LiteralPath "$Bin\xinput1_4.dll") -or (Test-Path -LiteralPath "$Bin\vise_core.dll"))) '0.5.0 loader removed'
Reset-Old
$null = [IO.Directory]::CreateDirectory("$Bin\plugins\.disabled")
[IO.File]::Move($menu, "$Bin\plugins\.disabled\vise-menu.asi")
[IO.File]::WriteAllText("$Bin\scripts\lib\ui_kit.luau", 'personal')
$before = Get-Tree
$lock = [IO.File]::Open("$Bin\xinput1_4.dll", 'Open', 'Read', 'Read')
try {
    $failed = $false
    try { [void][Vint.Launcher.Vise]::Configure($Root,$true) } catch { $failed = $true }
} finally { $lock.Dispose() }
Assert-Vise ($failed -and (Get-Tree) -ceq $before) 'a failed upgrade restores every file'
Assert-Vise (Set-Vise $true) 'upgrade from 0.5.0'
$new = Join-Path $Root 'new'
[IO.Compression.ZipFile]::ExtractToDirectory($zip, $new)
$new = Join-Path $new 'VISE-Runner-Bundle-1.2.2-windows-x64'
foreach ($file in Get-ChildItem -LiteralPath $new -Recurse -File) {
    $name = $file.FullName.Substring($new.Length + 1)
    if ($name -in 'vise.ini','scripts\lib\ui_kit.luau' -or $name -notmatch '^(plugins\\(?!\.disabled|vise-mnk)|profiles\\|scripts\\lib\\|licenses\\|mods\\|vise|ViceHook|xinput)') { continue }
    $target = if ($name -eq 'plugins\vise-menu.asi') { "$Bin\plugins\.disabled\vise-menu.asi" } else { Join-Path $Bin $name }
    Assert-Vise ((Get-FileHash -LiteralPath $target).Hash -eq (Get-FileHash -LiteralPath $file.FullName).Hash) "upgraded $name"
}
Assert-Vise (-not (Test-Path -LiteralPath $menu)) 'the menu stays off'
foreach ($item in 'scripts\nofilter.luau','scripts\lib\ui_kit.luau') { Assert-Vise ([IO.File]::ReadAllText((Join-Path $Bin $item)) -ceq 'personal') "kept $item" }
Assert-Vise ([IO.File]::ReadAllText("$Bin\vise.ini") -ceq "[vise]`r`nupdate_reminder = false`r`nenable_overlay = true`r`ntick_hz = 30`r`n") 'kept VISE settings'
$before = Get-Tree
Assert-Vise ((Set-Vise $true) -and (Get-Tree) -ceq $before) 'a second launch changes nothing'
Write-Output 'PASS. VISE desktop setup, package digests, 0.5.0 upgrade, disable, user file preservation and collision checks.'
