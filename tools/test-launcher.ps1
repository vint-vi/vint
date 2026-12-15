# Offline GUI checks. All files are synthetic and the child-process test runs
# the test assembly itself. No game, Classic UI, network or live saves needed.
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
$path = ($lines | Where-Object { $_.StartsWith('Plans: ') } | Select-Object -Last 1).Substring(7)
$fixture = Get-Content -LiteralPath $path -Encoding UTF8 -Raw | ConvertFrom-Json
$Root = $fixture.root
$Version = (Get-Content -LiteralPath (Join-Path $Root 'version.txt') -Raw).Trim()
Copy-Item -LiteralPath (Join-Path $repo 'release\launch-variables.txt') -Destination $Root
$UwDll = Join-Path $Root 'ultrawide\ultrawide-mod.dll'
$null = [IO.Directory]::CreateDirectory((Join-Path $Root 'logs'))
[IO.File]::WriteAllText((Join-Path $Root 'logs\dred-once'), '')

# Read only the pure launch planner and static defaults. Never dot-source the
# launcher script, whose normal startup can perform work in the install tree.
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $repo 'release\vint.ps1'),[ref]$tokens,[ref]$errors)
if ($errors) { throw ($errors -join [Environment]::NewLine) }
foreach ($statement in $ast.EndBlock.Statements) {
    if ($statement -is [System.Management.Automation.Language.AssignmentStatementAst] -and
        $statement.Left.Extent.Text -in '$Defaults','$SeriesProfiles','$GameKeys','$LowGame','$HighGame',
            '$LinkedQuality','$LinkedFsr','$LinkedFrameGen','$LinkedRes','$LinkedUw','$LinkedDisplay','$LinkedRate','$LinkedAntiLag') {
        . ([scriptblock]::Create($statement.Extent.Text))
    }
}
foreach ($name in 'Remove-Star','Get-Series','Get-SeriesProfile','Get-Profile','Get-ThemeHex',
    'Test-VintLaunchVariable','Set-VintExtraVariables','Get-Launch','Get-UltrawideSize','Get-GameDisplay',
    'Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameFsrVersion','Set-FrameGenKey') {
    $node = $ast.Find({
        param($n)
        $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name
    }, $true)
    if (!$node) { throw "Missing launcher helper $name" }
    # Supply synthetic monitor dimensions to both implementations.
    $source = $node.Extent.Text.Replace('[System.Windows.Forms.Screen]::PrimaryScreen.Bounds', '$hw')
    . ([scriptblock]::Create($source))
}
function Test-WindowsHdr { return $false }

function Compare-LauncherPlan($description, $expected, $actual) {
    $names = @($actual.PSObject.Properties.Name)
    foreach ($key in $expected.Keys) {
        if ($key -notin $names -or [string]$expected[$key] -cne [string]$actual.$key) {
            throw "$description differs at $key ('$($expected[$key])' vs '$($actual.$key)')."
        }
    }
    foreach ($key in $names) {
        if (!$expected.Contains($key)) { throw "$description includes an unexpected key $key." }
    }
}

# Mark fresh settings as current so they need no one-off migration.
$Defaults.SmoothOnce = '6'
Compare-LauncherPlan 'Defaults' $Defaults $fixture.defaults
foreach ($case in $fixture.cases) {
    $hw = $case.hw
    $s = [ordered]@{}
    foreach ($item in $case.settings.PSObject.Properties) { $s[$item.Name] = [string]$item.Value }
    $legacy = Get-Launch $hw $s
    Compare-LauncherPlan "$($case.name) environment" $legacy.Env $case.env
    Compare-LauncherPlan "$($case.name) game settings" $legacy.Game $case.game
    if (($legacy.Cmd -join ' ') -cne $case.args) { throw "$($case.name) arguments differ." }
}
"PASS, $($fixture.cases.Count) Classic launch plans matched. UI renders in $out"
