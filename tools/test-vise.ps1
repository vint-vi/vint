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

$regularIni = "$Bin\plugins\Kerosene\settings.ini"
$initial = [IO.File]::ReadAllText($regularIni)
Assert-Vise ($initial.Contains('menu_pad=LB+Down') -and $initial.Contains('menu_key=auto')) 'Kerosene and VISE have separate pad chords'
$manual = $initial.Replace('menu_pad=LB+Down', 'menu_pad=LB+Up')
[IO.File]::WriteAllText($regularIni, $manual)
[void]$mods.GetType().GetMethod('AddKerosene', $any, $null, @([IO.Stream]), $null).Invoke($mods, [object[]]@([IO.MemoryStream]::new($kerosene)))
Assert-Vise ([IO.File]::ReadAllText($regularIni) -ceq $manual) 'regular Kerosene keeps an existing pad chord'

# The native runner loads a dedicated tree. Exercise selection and refusal
# without invoking the game, the runner or any plugin code.
$homeDir = Join-Path $Root 'native-data'
$stage = Join-Path $homeDir 'vise'
$nativeMethod = [Vint.Launcher.Vise].GetMethod('PrepareNative', $any)
function Get-ViseMode {
    $nativeMethod.Invoke($null, [object[]]@([string]$Root, [string]$homeDir))
}
function Assert-NativeViseRefusal([string]$message) {
    try { [void](Get-ViseMode) }
    catch {
        if ($_.Exception.GetBaseException().Message -like "*$message*") { return }
        throw
    }
    throw "Expected native VISE refusal for $message"
}
function Assert-NativeViseFiles([string]$mode, [string[]]$plugins) {
    $dir = Join-Path $stage $mode
    Assert-Vise ((Get-ViseMode) -ceq $mode) "native $mode selected"
    $expected = 'ViceHook.dll','vise_core.dll','vise-bundle.json','profiles\1.0.2.1.json','profiles\natives.1.0.2.1.json','licenses\VISE.txt','licenses\Kerosene.txt'
    foreach ($item in ($expected + $plugins)) {
        Assert-Vise ((Get-FileHash -LiteralPath "$dir\$item").Hash -eq (Get-FileHash -LiteralPath "$Bin\$item").Hash) "$mode verified $item"
    }
    $managed = "[vise]`ntick_hz = 60`ngame_tick = frame`nenable_plugin_watch = false`nenable_luau_watch = false`nupdate_reminder = false`n"
    Assert-Vise ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$dir\vise.ini")) -ceq $managed) "$mode managed settings"
    Assert-Vise ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$dir\ViceHook.ini")) -ceq "[keys]`nreload_key=145`n") "$mode managed keys"
    $code = Get-ChildItem -LiteralPath $dir -File -Recurse | Where-Object Extension -In '.dll','.asi','.exe','.luau','.lua'
    Assert-Vise (@($code).Count -eq $(if ($mode -eq 'both') { 4 } else { 3 })) "$mode contains only expected code"
    Assert-Vise ((Test-Path -LiteralPath "$dir\plugins\locales") -eq ($mode -ne 'kerosene')) "$mode menu locales"
    Assert-Vise ((Test-Path -LiteralPath "$dir\plugins\Kerosene") -eq ($mode -ne 'menu')) "$mode Kerosene data"
    foreach ($item in 'xinput1_4.dll','mods','scripts','plugins\user.asi','plugins\vise-vfs.asi','plugins\vise-textures.asi','plugins\vise-luau.asi') {
        Assert-Vise (-not (Test-Path -LiteralPath "$dir\$item")) "$mode omitted $item"
    }
}

$regularKero = "$Bin\plugins\Kerosene.asi"
$disabledKero = "$Bin\plugins\.disabled\Kerosene.asi"
$disabledMenu = "$Bin\plugins\.disabled\vise-menu.asi"
$menuFiles = 'plugins\vise-menu.asi','plugins\locales\de.json'
$keroseneFiles = 'plugins\Kerosene.asi','plugins\Kerosene\vehicles.txt','plugins\Kerosene\locales\en-US.ini'
[IO.File]::Move($regularKero, $disabledKero)
[IO.File]::Move($menu, $disabledMenu)
Assert-Vise ((Get-ViseMode) -eq 'off' -and -not (Test-Path -LiteralPath $stage)) 'native off makes no install'
[IO.File]::Move($disabledMenu, "$Root\menu.saved")
Assert-Vise ((Get-ViseMode) -ceq 'menu') 'new installation defaults to the bundled menu'
[IO.File]::Move("$Root\menu.saved", $menu)
Assert-NativeViseFiles 'menu' $menuFiles
[IO.File]::Move($menu, $disabledMenu)
[IO.File]::Move($disabledKero, $regularKero)
$original = [IO.File]::ReadAllBytes($regularKero)
[IO.File]::AppendAllText($regularKero, 'custom')
Assert-NativeViseRefusal 'bundled with VINT'
Assert-Vise (-not (Test-Path -LiteralPath "$stage\kerosene")) 'custom plugin stages nothing'
[IO.File]::WriteAllBytes($regularKero, $original)
Assert-NativeViseFiles 'kerosene' $keroseneFiles
[IO.File]::Move($disabledMenu, $menu)
Assert-NativeViseFiles 'both' ($menuFiles + $keroseneFiles)

$both = "$stage\both"
$personal = "$both\plugins\Kerosene\settings.ini"
$menuSettings = "$both\plugins\vise-menu-settings.json"
Assert-Vise ([IO.File]::ReadAllText($personal).Contains('menu_key=F7')) 'native Kerosene owns F7'
Assert-Vise ([IO.File]::ReadAllText($personal).Contains('update_check=0')) 'native Kerosene skips update check'
Assert-Vise ([IO.File]::ReadAllText($personal).Contains('menu_pad=LB+Down')) 'native Kerosene and VISE have separate pad chords'
[IO.File]::WriteAllText($personal, 'menu_pad=RB+Up')
[IO.File]::WriteAllText($menuSettings, '{}')
[IO.File]::WriteAllText("$both\vise.log", 'log')
[IO.File]::Delete("$both\ViceHook.dll")
foreach ($item in 'plugins\Kerosene\other.asi','plugins\extra.Luau','xinput1_4.dll','plugins\user.asi','profiles\other.json') {
    [IO.File]::WriteAllText("$both\$item", 'unexpected')
    Assert-NativeViseRefusal 'unexpected or changed'
    Assert-Vise (-not (Test-Path -LiteralPath "$both\ViceHook.dll")) 'refuse unknown files before repairing'
    [IO.File]::Delete("$both\$item")
}
foreach ($item in 'vise_core.dll','plugins\Kerosene.asi','plugins\vise-menu.asi','vise.ini','ViceHook.ini','vise-bundle.json','profiles\1.0.2.1.json') {
    $before = [IO.File]::ReadAllBytes("$both\$item")
    [IO.File]::AppendAllText("$both\$item", 'changed')
    Assert-NativeViseRefusal 'unexpected or changed'
    [IO.File]::WriteAllBytes("$both\$item", $before)
}
$link = "$both\plugins\Kerosene\linked"
$null = New-Item -ItemType Junction -Path $link -Target "$Bin\plugins\Kerosene"
try { Assert-NativeViseRefusal 'link' } finally { [IO.Directory]::Delete($link) }
$null = New-Item -ItemType HardLink -Path "$link.ini" -Target "$Bin\plugins\Kerosene\settings.ini"
try { Assert-NativeViseRefusal 'hard links' } finally { [IO.File]::Delete("$link.ini") }
Assert-NativeViseFiles 'both' ($menuFiles + $keroseneFiles)
Assert-Vise ([IO.File]::ReadAllText($personal) -ceq 'menu_pad=RB+Up' -and [IO.File]::ReadAllText($menuSettings) -ceq '{}') 'native user settings survive repair'
Assert-Vise ([IO.File]::ReadAllText("$Bin\plugins\Kerosene\settings.ini").Contains('update_check=0')) 'regular settings isolated'
Assert-Vise ([IO.File]::ReadAllText("$stage\kerosene\plugins\Kerosene\settings.ini").Contains('update_check=0')) 'other modes isolated'

# The test never executes third-party code. Stage disabled and active files
# independently and give the Rust loader a real cross-language digest fixture.
$selection = [Vint.Launcher.Vise].GetMethod('PrepareNativeSelection', $any)
function Get-CustomSelection {
    $selection.Invoke($null, [object[]]@([string]$Root, [string]$homeDir, $true))
}
[IO.File]::WriteAllText("$Bin\plugins\sample.asi", "test data")
[IO.File]::WriteAllText("$Bin\plugins\.disabled\hidden.asi", "disabled")
[IO.File]::WriteAllText("$Bin\scripts\user.luau", 'vise.log("VINT second script")')
$sampleSource = 'assert(require("sample") == 2) vise.log("VINT loaded module")'
[IO.File]::WriteAllText("$Bin\scripts\sample.luau", $sampleSource)
[IO.File]::WriteAllText("$Bin\scripts\lib\sample.luau", "return 2")
$custom = Get-CustomSelection
Assert-Vise ($custom -cmatch '^custom-[0-9a-f]{64}$') 'native custom launch key'
Assert-Vise ([IO.File]::ReadAllText("$stage\$custom\plugins\Kerosene\settings.ini").Contains('menu_pad=LB+Down')) 'custom selection uses separate pad chords'
Assert-Vise ($custom.Substring(7) -eq (Get-FileHash -LiteralPath "$stage\$custom\selection.sha256").Hash) 'manifest is bound to launch key'
foreach ($name in 'plugins\sample.asi','plugins\vise-luau.asi','plugins\vise-menu.asi','plugins\Kerosene.asi','scripts\sample.luau','scripts\lib\sample.luau') {
    $relative = if ($name.StartsWith('scripts')) { 'selected\' + $name } else { $name }
    Assert-Vise ((Get-FileHash -LiteralPath "$stage\$custom\$relative").Hash -eq (Get-FileHash -LiteralPath "$Bin\$name").Hash) "native custom staged $name"
}
$watched = "$stage\$custom\selected"
$luauIni = "[vise]`ntick_hz = 60`ngame_tick = frame`nenable_plugin_watch = false`nenable_luau_watch = true`nscripts_dir = selected/scripts`nupdate_reminder = false`n"
Assert-Vise ([IO.File]::ReadAllText("$stage\$custom\vise.ini") -ceq $luauIni) 'Luau discovery limited to selected scripts'
foreach ($unexpected in 'packages','scripts\extra.luau','scripts\lib\extra.luau','scripts\lib\extra') {
    $rejected = $false
    try {
        if ($unexpected.EndsWith('.luau')) { [IO.File]::WriteAllText("$watched\$unexpected", 'return 3') }
        else { $null = [IO.Directory]::CreateDirectory("$watched\$unexpected") }
    } catch { $rejected = $_.Exception.GetBaseException() -is [UnauthorizedAccessException] }
    Assert-Vise $rejected "Luau snapshot refuses $unexpected"
}
[IO.File]::WriteAllText("$watched\scripts\.data\sample.json", '{}')
Assert-Vise (-not (Test-Path -LiteralPath "$stage\$custom\plugins\hidden.asi")) 'disabled plugin excluded'
Assert-Vise ((Get-ViseMode) -ceq 'both' -and (Get-CustomSelection) -ceq $custom) 'bundled and custom selections stay separate'
[IO.File]::AppendAllText("$stage\$custom\selected\scripts\sample.luau", "changed")
$rejected = $false
try { [void](Get-CustomSelection) } catch { $rejected = $_.Exception.GetBaseException().Message -like '*changed file*' }
Assert-Vise $rejected 'native custom staged script tampering refused'
[IO.File]::WriteAllText("$stage\$custom\selected\scripts\sample.luau", $sampleSource)
[IO.File]::Move("$Bin\plugins\sample.asi", "$Bin\plugins\.disabled\sample.asi")
$next = Get-CustomSelection
Assert-Vise ($custom -cne $next -and -not (Test-Path -LiteralPath "$stage\$next\plugins\sample.asi")) 'plugin disabled on next Play'

Assert-Vise ([IO.File]::ReadAllText("$watched\scripts\.data\sample.json") -ceq '{}') 'script storage survives repeated setup'
foreach ($name in 'sample.luau','user.luau') {
    if (Test-Path -LiteralPath "$Bin\scripts\$name") { [IO.File]::Move("$Bin\scripts\$name", "$Bin\scripts\$name.off") }
}
[IO.File]::Move("$Bin\plugins\.disabled\sample.asi", "$Bin\plugins\sample.asi")
$pluginsOnly = Get-CustomSelection
Assert-Vise (([IO.File]::ReadAllText("$stage\$pluginsOnly\vise.ini")).Contains("enable_luau_watch = false")) 'no watcher without active scripts'
Assert-Vise (-not (Test-Path -LiteralPath "$stage\$pluginsOnly\selected")) 'no script tree in plugin-only selection'
[IO.File]::Move("$Bin\plugins\sample.asi", "$Bin\plugins\.disabled\sample.asi")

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
Assert-NativeViseRefusal 'SHA-256 mismatch'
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
Write-Output 'PASS. VISE desktop and isolated full renderer setup, package digests, 0.5.0 upgrade, disable, user file preservation and collision checks.'
