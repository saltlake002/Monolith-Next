# Sample raw counters so sub-percent CPU/GPU time isn't rounded to zero.
[CmdletBinding()]
param([ValidateRange(5,3600)][int]$Seconds = 30)
$ErrorActionPreference = 'Stop'

function Get-MonolithCounters {
    $processes = @(Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "Name LIKE 'Monolith%'" |
        Where-Object Name -Match '^Monolith(#\d+)?$')
    if (!$processes.Count) { throw 'Monolith is not running' }
    $filter = ($processes | ForEach-Object {"Name LIKE 'pid_$($_.IDProcess)_%'"}) -join ' OR '
    $gpu = @{}
    foreach ($engine in Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine -Filter $filter) {
        $gpu[$engine.Name] = $engine
    }
    @{ Processes=$processes; Engines=$gpu }
}

$first = Get-MonolithCounters
Start-Sleep -Seconds $Seconds
$last = Get-MonolithCounters
if ($first.Processes.Count -ne $last.Processes.Count) { throw 'Process count changed. Repeat the measurement.' }
foreach ($p in $last.Processes) {
    $old = $first.Processes | Where-Object IDProcess -eq $p.IDProcess
    if (!$old -or $old.ElapsedTime -ne $p.ElapsedTime) { throw 'Process restarted. Repeat the measurement.' }
    $dt = $p.Timestamp_Sys100NS - $old.Timestamp_Sys100NS
    $busy = foreach ($name in $last.Engines.Keys) {
        if ($name -notlike "pid_$($p.IDProcess)_*" -or !$first.Engines.ContainsKey($name)) {continue}
        $a = $first.Engines[$name]
        $b = $last.Engines[$name]
        if ($b.Timestamp_Sys100NS -gt $a.Timestamp_Sys100NS -and $b.RunningTime -ge $a.RunningTime) {
            100.0 * ($b.RunningTime - $a.RunningTime) / ($b.Timestamp_Sys100NS - $a.Timestamp_Sys100NS)
        }
    }
    [pscustomobject]@{
        PID = $p.IDProcess
        CPUPercent = [Math]::Round(100.0 * ($p.PercentProcessorTime - $old.PercentProcessorTime) / $dt / [Environment]::ProcessorCount, 4)
        PrivateMiB = [Math]::Round($p.WorkingSetPrivate / 1MB, 2)
        BusiestGpuPercent = $(if ($null -ne $busy) { [Math]::Round(($busy | Measure-Object -Maximum).Maximum, 4) })
        Threads = $p.ThreadCount
        ReadKiBps = [Math]::Round(($p.IOReadBytesPerSec - $old.IOReadBytesPerSec) * 1e7 / $dt / 1KB, 1)
        WriteKiBps = [Math]::Round(($p.IOWriteBytesPerSec - $old.IOWriteBytesPerSec) * 1e7 / $dt / 1KB, 1)
    }
}
