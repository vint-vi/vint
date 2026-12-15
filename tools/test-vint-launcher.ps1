# Parse the launcher and exercise the isolated benchmark data helper on synthetic files.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '..\release'
foreach ($script in 'bench-watch.ps1','vint.ps1') {
    $tokens = $null
    $issues = $null
    $file = (Resolve-Path -LiteralPath (Join-Path $root $script)).Path
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($file,[ref]$tokens,[ref]$issues)
    if ($issues) { throw ($issues -join [Environment]::NewLine) }
}
foreach ($name in 'Test-VintLaunchVariable', 'Set-VintExtraVariables') {
    $node = $ast.Find({
        param($n)
        $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name
    }, $true)
    if (-not $node) { throw "Missing launcher helper $name" }
    . ([scriptblock]::Create($node.Extent.Text))
}
$envMap = @{ VINT_COPY_ON_GRAPHICS = 1 }
if ($ast.Extent.Text -match '(?i)\b(?:sixm\w*|VINT_COOP\w*|Multiplayer)\b') {
    throw 'A removed multiplayer control or download remains in Classic'
}
Set-VintExtraVariables $envMap 'VINT_COOP=1;VINT_COOP_PORT=1234;VINT_COOP_LIVE=1;VINT_COOP_DLL=unused'
if ($envMap.Count -ne 1) { throw 'A retired launch switch has reached the running environment' }
Set-VintExtraVariables $envMap 'VINT_COPY_ON_GRAPHICS=0;VINT_GRAPHICS_UPLOAD_KIB=16384; VINT_LOCAL_UPLOAD_MIB=128 ;VINT_SPLIT_RECORDERS=1;VINT_PRIMARY_RECORDERS=1;VINT_SKIP_UNUSED_COMPUTE_WAIT=0;VINT_LOG=info,one=debug;VINT_UNKNOWN=0;PATH=ignore;VINT_HOUSE_WALK=1;VINT_RAY_REGENERATION=1;VINT_PICTURE_CAPTURES=1;VINT_RAY_REGENERATION_BAD=1;VINT_RAY_SCOPE=water;VINT_TEMPORAL_AA=off;VINT_HEAT_HAZE=on;VINT_HEAT_HAZE_INVALID=1'
foreach ($expectedPair in 'VINT_COPY_ON_GRAPHICS=0','VINT_GRAPHICS_UPLOAD_KIB=16384','VINT_LOCAL_UPLOAD_MIB=128','VINT_SPLIT_RECORDERS=1','VINT_PRIMARY_RECORDERS=1','VINT_SKIP_UNUSED_COMPUTE_WAIT=0','VINT_LOG=info,one=debug','VINT_RAY_REGENERATION=1','VINT_RAY_SCOPE=water','VINT_TEMPORAL_AA=off','VINT_HEAT_HAZE=on') {
    $key, $value = $expectedPair -split '=', 2
    if (-not (Test-VintLaunchVariable $key) -or $envMap[$key] -ne $value) { throw "Unexpected launch value for $key" }
}
if ($envMap.Count -ne 11 -or (Test-VintLaunchVariable 'VINT_LOCAL_UPLOAD_MIB_SUFFIX') -or (Test-VintLaunchVariable 'VINT_HOUSE_WALK')) {
    throw 'Unexpected launcher setting accepted'
}

$picture = $ast.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.IfStatementAst] -and
        $node.Extent.Text.StartsWith('if ($s.RayRegeneration ')
}, $true)
if ($picture.Count -ne 1) { throw 'Missing picture setting' }
foreach ($choice in 'On', 'Off', '', 'Invalid') {
    $s = @{ RayRegeneration = $choice }
    $e = @{}
    . ([scriptblock]::Create($picture[0].Extent.Text))
    if ($choice -eq 'On') {
        if ($e.Count -ne 1 -or $e.VINT_RAY_REGENERATION -ne 1) { throw 'Unexpected Ray Regeneration mapping' }
    } elseif ($e.Count) { throw 'Ray Regeneration should require an explicit opt-in' }
}
$surface = $ast.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.IfStatementAst] -and
        $node.Extent.Text.StartsWith('if ($s.RayScope ')
}, $true)
if ($surface.Count -ne 1) { throw 'Missing reflection surface setting' }
foreach ($scope in 'Auto','All','Opaque','Water','Glass','Unknown') {
    # Starting Off must retain scope for the live F10 switch.
    $s = @{ RayRegeneration = 'Off'; RayScope = $scope }
    $e = @{}
    . ([scriptblock]::Create($picture[0].Extent.Text))
    . ([scriptblock]::Create($surface[0].Extent.Text))
    if ($scope -in 'All','Opaque','Water','Glass') {
        if ($e.VINT_RAY_SCOPE -cne $scope.ToLowerInvariant()) { throw "Wrong reflection scope for $scope" }
    } elseif ($e.ContainsKey('VINT_RAY_SCOPE')) { throw 'Invalid or redundant scope emitted' }
}
$dof = $ast.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.IfStatementAst] -and
        $node.Extent.Text.StartsWith('if ($s.DepthOfField ')
}, $true)
if ($dof.Count -ne 1) { throw 'Missing depth of field mapping' }
foreach ($choice in 'On','Off','Unknown') {
    $s = @{ DepthOfField = $choice }
    $e = @{}
    . ([scriptblock]::Create($dof[0].Extent.Text))
    if ($choice -eq 'Unknown') {
        if ($e.Count) { throw 'Invalid depth of field choice' }
    } elseif ($e.VINT_DOF -cne $choice.ToLowerInvariant()) { throw "Depth of field $choice not applied" }
}
foreach ($effect in 'ray_regeneration','dof','vignette') {
    if (-not $ast.Extent.Text.Contains("`$game['$effect'] = 'default'")) { throw "Missing launch preference for $effect" }
}
$migrate = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.IfStatementAst] -and
        $node.Extent.Text.StartsWith('if ($s.SmoothOnce -notin ')
}, $true)
$s = @{ SmoothOnce = '6'; Compile = 'Custom' }
. ([scriptblock]::Create($migrate.Extent.Text))
if ($s.SmoothOnce -ne '6' -or $s.Compile -ne 'Custom') { throw 'Migrated settings were reset on launch' }
foreach ($mode in 'Smooth','Complete') {
    $s = @{ SmoothOnce = ''; Compile = $mode }
    . ([scriptblock]::Create($migrate.Extent.Text))
    if ($s.Compile -ne $mode) { throw 'A saved compile choice was reset during migration' }
}
$preset = $ast.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.AssignmentStatementAst] -and $node.Left.Extent.Text -eq '$BenchPreset'
},$true)
if ($preset.Count -ne 1) { throw 'Expected one benchmark preset' }
$table = $preset[0].Right.Find({
    param($node)
    $node -is [System.Management.Automation.Language.HashtableAst]
},$true)
$fields = @{}
foreach ($item in $table.KeyValuePairs) {
    $fields[$item.Item1.Value] = $item.Item2.Extent.Text.Trim("'")
}
$expected = @{
    Console='Series X'
    Resolution='1440p'
    FrameGen='Off'
    Upscaler='FSR'
    UpscaleQuality='Native'
    FsrVersion='4.1 (FSR 4)'
    RayRegeneration='Off'
    D_motion_blur='Profile'
    Mods='Off'
}
foreach ($key in $expected.Keys) {
    if ($fields[$key] -ne $expected[$key]) { throw "Unexpected setting for $key" }
}
if (($fields.Extra -split ';') -notcontains 'VINT_KEPT_MIPS_ADAPTIVE=1') { throw 'Missing adaptive cache' }
if (-not $ast.Extent.Text.Contains("Join-Path `$Bin 'vint.exe'")) { throw 'Missing Vint executable' }
if (-not $ast.Extent.Text.Contains('<TextBlock Text="Vint"')) { throw 'Missing Vint sidebar' }
if (-not (Test-Path -LiteralPath (Join-Path $root 'Vint Launcher.cmd'))) { throw 'Missing launcher' }
$helper = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'New-BenchmarkData'
},$true)
. ([scriptblock]::Create($helper.Extent.Text))
$frameGen = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Set-FrameGenKey'
},$true)
. ([scriptblock]::Create($frameGen.Extent.Text))
$launch = @{Env=@{VINT_FRAME_GENERATION='off'};Game=@{}}
Set-FrameGenKey $launch
if ($launch.Game.frame_gen -ne 'off') { throw 'Unexpected frame generation setting' }
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$testDir = Join-Path $tempRoot ('VintTest-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testDir -ErrorAction Stop | Out-Null
try {
    $seed = Join-Path $testDir 'bench\save'
    foreach ($state in 'missing','empty') {
        if ($state -eq 'empty') { New-Item -ItemType Directory -Path $seed -Force | Out-Null }
        $refused = $false
        try { New-BenchmarkData $testDir 'AB12' | Out-Null } catch { $refused = $true }
        if (-not $refused) { throw "Accepted $state save seed" }
    }
    $save = Join-Path $seed 'slot'
    Set-Content -LiteralPath $save -Value 'seed'
    $real = Join-Path $testDir 'data\AB12'
    New-Item -ItemType Directory -Path $real -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $real 'settings.ini') -Value 'original'
    $first = New-BenchmarkData $testDir 'AB12'
    Set-Content -LiteralPath (Join-Path $first 'AB12\saves\slot') -Value 'later'
    Set-Content -LiteralPath (Join-Path $first 'AB12\settings.ini') -Value 'changed'
    $second = New-BenchmarkData $testDir 'AB12'
    if ($first -eq $second -or (Get-Content -LiteralPath $save) -ne 'seed' -or
        (Get-Content -LiteralPath (Join-Path $second 'AB12\saves\slot')) -ne 'seed' -or
        (Get-Content -LiteralPath (Join-Path $second 'AB12\settings.ini')) -ne 'original') {
        throw 'Benchmark did not isolate the two runs'
    }
} finally {
    $actual = (Resolve-Path -LiteralPath $testDir).Path
    if ($actual -eq $testDir -and (Split-Path -Parent $actual) -eq $tempRoot.TrimEnd('\') -and
        (Split-Path -Leaf $actual) -match '^VintTest-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $actual -Recurse -Force
    }
}
Write-Output 'Vint launcher syntax, benchmark preset and save isolation verified.'
