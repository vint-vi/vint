# Started hidden by the launcher's Run benchmark: waits for the drive bench's done file, closes the game,
# then scores the lap only with one new performance log and writes result.txt beside tp-log.txt.
param([Parameter(Mandatory)][string]$Dir, [string]$Root, [int]$MaxMin = 25, [switch]$Quiet,
      [Parameter(Mandatory)][int]$ChildId, [Parameter(Mandatory)][long]$StartTicks)
if (-not $Root) { $Root = Split-Path -Parent $MyInvocation.MyCommand.Path }
$child = Get-Process -Id $ChildId -ErrorAction Stop
if ($child.ProcessName -ne 'vint' -or $child.StartTime.ToUniversalTime().Ticks -ne $StartTicks) {
    throw 'The benchmark process has changed.'
}
$done = Join-Path $Dir 'done.txt'
$until = (Get-Date).AddMinutes($MaxMin)
while (-not (Test-Path -LiteralPath $done) -and (Get-Date) -lt $until) {
    Start-Sleep 2
    if ($child.HasExited) { break }
}
Start-Sleep 2
if (-not $child.HasExited) { $child.Kill(); [void]$child.WaitForExit(10000) }

$tp = Join-Path $Dir 'tp-log.txt'
$lines = if (Test-Path -LiteralPath $tp) { Get-Content -LiteralPath $tp } else { @() }
$start = $lines | Where-Object { $_ -match 'lap 1 start(ed)? unix=([\d.]+)' } | Select-Object -First 1 | ForEach-Object { [double]([regex]::Match($_, 'unix=([\d.]+)').Groups[1].Value) }
$end = $lines | Where-Object { $_ -match '(finished|stopped|failed).*unix=([\d.]+)' } | Select-Object -Last 1 | ForEach-Object { [double]([regex]::Match($_, 'unix=([\d.]+)').Groups[1].Value) }
$deaths = @($lines | Where-Object { $_ -match 'DEATH/RESPAWN' }).Count
$candidates = @(Get-ChildItem (Join-Path $Root 'logs') -Filter 'perf-*.csv' -ErrorAction SilentlyContinue |
    Where-Object { $_.CreationTimeUtc.Ticks -ge $StartTicks })
$csv = if ($candidates.Count -eq 1) { $candidates[0] }

$out = @()
if (-not $csv) { $out += 'Expected exactly one new perf log. Check the bench feature and concurrent runs.' }
elseif (-not $start) { $out += "The fly never started (see $tp and the run log)." }
else {
    if (-not $end) { $end = [double]::MaxValue }
    $rows = @(Import-Csv -LiteralPath $csv.FullName | Where-Object { $t = [double]$_.unix_ms / 1000; $t -ge ($start + 5) -and $t -le $end -and [double]$_.fps -gt 0 })
    if ($rows.Count -lt 10) { $out += "Too few perf rows in the lap window ($($rows.Count))." }
    else {
        $fps = @($rows | ForEach-Object { [double]$_.fps } | Sort-Object)
        $p99 = @($rows | ForEach-Object { [double]$_.present_p99_ms } | Sort-Object)
        $avg = ($fps | Measure-Object -Average).Average
        $low1 = $fps[[math]::Floor($fps.Count * 0.01)]
        $low5 = $fps[[math]::Floor($fps.Count * 0.05)]
        $at60 = 100 * @($fps | Where-Object { $_ -ge 58 }).Count / $fps.Count
        $worstMs = $p99[-1]
        $out += ('avg {0:N1} fps | 1% low {1:N1} | 5% low {2:N1} | seconds at 58+ fps {3:N0}% | worst p99 frame {4:N1} ms | {5} s | deaths {6}' -f $avg, $low1, $low5, $at60, $worstMs, $fps.Count, $deaths)
        $cpu = ($rows | ForEach-Object { [double]$_.process_cpu_pct } | Measure-Object -Average).Average
        $prep = ($rows | ForEach-Object { [double]$_.preparing_ms } | Measure-Object -Average).Average
        $gw = ($rows | ForEach-Object { [double]$_.gpu_wait_ms } | Measure-Object -Average).Average
        $out += ('host: preparing {0:N1} ms, waiting for card {1:N1} ms, process CPU {2:N0}%' -f $prep, $gw, $cpu)
    }
}
$out += "perf log: $($csv.FullName)"
$out | Set-Content -LiteralPath (Join-Path $Dir 'result.txt') -Encoding UTF8
if (-not $Quiet) {
    Add-Type -AssemblyName PresentationFramework
    [void][Windows.MessageBox]::Show(($out -join "`n`n"), 'Vint benchmark result')
}
