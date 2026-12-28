# Lightweight read-only performance diagnostic profiler for Monolith Desktop.
# Compatible with Windows PowerShell 5.1. Collects OS process/GUI/GPU counters only;
# never captures user content and never modifies configuration.
[CmdletBinding()]
param(
    [Alias('Id')]
    [ValidateRange(1, 2147483647)]
    [int]$ProcessId,

    [Alias('Duration', 'Seconds')]
    [ValidateRange(1, 86400)]
    [double]$DurationSeconds = 30,

    [Alias('Interval')]
    [ValidateRange(0.2, 3600)]
    [double]$IntervalSeconds = 1,

    [Alias('Csv', 'OutputCsv')]
    [string]$CsvPath,

    [string]$Scenario,

    [string]$ExecutablePath,

    [switch]$Quiet
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($IntervalSeconds -gt $DurationSeconds) {
    throw "IntervalSeconds ($IntervalSeconds) must be less than or equal to DurationSeconds ($DurationSeconds)."
}

function Normalize-FullPath {
    param([string]$PathValue)
    if ([string]::IsNullOrWhiteSpace($PathValue)) { return $null }
    $trimmed = $PathValue.Trim()
    if ($trimmed.StartsWith('\\?\')) {
        $trimmed = $trimmed.Substring(4)
    }
    try {
        return [System.IO.Path]::GetFullPath($trimmed)
    } catch {
        return $trimmed
    }
}

function Split-WindowsCommandLine {
    param([string]$CommandLine)
    $tokens = New-Object System.Collections.Generic.List[string]
    if ([string]::IsNullOrWhiteSpace($CommandLine)) {
        return ,$tokens.ToArray()
    }
    $sb = New-Object System.Text.StringBuilder
    $inQuotes = $false
    $len = $CommandLine.Length
    $i = 0
    while ($i -lt $len) {
        $ch = $CommandLine[$i]
        if ([char]::IsWhiteSpace($ch) -and -not $inQuotes) {
            if ($sb.Length -gt 0) {
                $tokens.Add($sb.ToString())
                [void]$sb.Clear()
            }
            $i++
            continue
        }
        if ($ch -eq '\') {
            $bsCount = 0
            while ($i -lt $len -and $CommandLine[$i] -eq '\') {
                $bsCount++
                $i++
            }
            if ($i -lt $len -and $CommandLine[$i] -eq '"') {
                $pairCount = [int][Math]::Floor($bsCount / 2)
                if ($pairCount -gt 0) {
                    [void]$sb.Append('\', $pairCount)
                }
                if (($bsCount % 2) -eq 1) {
                    [void]$sb.Append('"')
                } else {
                    $inQuotes = -not $inQuotes
                }
                $i++
            } else {
                [void]$sb.Append('\', $bsCount)
            }
            continue
        }
        if ($ch -eq '"') {
            if ($inQuotes -and ($i + 1) -lt $len -and $CommandLine[$i + 1] -eq '"') {
                [void]$sb.Append('"')
                $i += 2
            } else {
                $inQuotes = -not $inQuotes
                $i++
            }
            continue
        }
        [void]$sb.Append($ch)
        $i++
    }
    if ($sb.Length -gt 0) {
        $tokens.Add($sb.ToString())
    }
    return $tokens.ToArray()
}

function Classify-MonolithCommandLine {
    param([string]$CommandLine)

    if ([string]::IsNullOrWhiteSpace($CommandLine)) {
        return [pscustomobject]@{
            IsMainDesktop = $false
            Reason        = 'command line unavailable'
            Mode          = $null
        }
    }

    $tokens = @(Split-WindowsCommandLine -CommandLine $CommandLine)
    $argsList = @()
    if ($tokens.Count -gt 1) {
        $argsList = @($tokens[1..($tokens.Count - 1)])
    }

    if ($argsList.Count -eq 0) {
        return [pscustomobject]@{
            IsMainDesktop = $true
            Reason        = 'matched'
            Mode          = 'default'
        }
    }

    $excludedFlags = @(
        '--watch',
        '--guard',
        '--agent',
        '--companion',
        '--check-ai',
        '--collector-worker',
        '--collector-parent',
        '--autostart',
        '--studio',
        '--relaunch',
        '--handoff-from',
        '--quit',
        '--restore',
        '--install',
        '--uninstall',
        '--claude-statusline',
        '--version',
        '--help',
        '-h',
        '/?'
    )

    foreach ($arg in $argsList) {
        $lower = $arg.ToLowerInvariant()
        if ($excludedFlags -contains $lower) {
            return [pscustomobject]@{
                IsMainDesktop = $false
                Reason        = "excluded role ($lower)"
                Mode          = $lower
            }
        }
    }

    $allowedDesktopFlags = @('--try', '--desktop', '--display')
    foreach ($arg in $argsList) {
        $lower = $arg.ToLowerInvariant()
        if ($allowedDesktopFlags -notcontains $lower) {
            return [pscustomobject]@{
                IsMainDesktop = $false
                Reason        = 'non-desktop arguments'
                Mode          = $null
            }
        }
    }

    return [pscustomobject]@{
        IsMainDesktop = $true
        Reason        = 'matched'
        Mode          = ($argsList -join ' ')
    }
}

function Resolve-TargetProcess {
    param(
        [int]$ExplicitPid,
        [string]$TargetExePath
    )

    if ($ExplicitPid -gt 0) {
        try {
            $procObj = [System.Diagnostics.Process]::GetProcessById($ExplicitPid)
        } catch {
            throw "Process ID $ExplicitPid was not found."
        }
        $cimInfo = $null
        try {
            $cimInfo = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId = $ExplicitPid" -Verbose:$false -ErrorAction Stop
        } catch {
            $cimInfo = $null
        }
        $exePath = if ($cimInfo -and $cimInfo.ExecutablePath) { Normalize-FullPath $cimInfo.ExecutablePath } else { $null }
        $modeNote = 'explicit -ProcessId'
        $isMonolithImage = $exePath -and [string]::Equals([System.IO.Path]::GetFileName($exePath), 'Monolith.exe', [System.StringComparison]::OrdinalIgnoreCase)
        if ($isMonolithImage -and $cimInfo -and $cimInfo.CommandLine) {
            $cls = Classify-MonolithCommandLine -CommandLine $cimInfo.CommandLine
            if ($cls.IsMainDesktop) {
                $modeNote = "$($cls.Mode), explicit -ProcessId"
            } elseif ($cls.Reason) {
                $modeNote = "$($cls.Reason), explicit -ProcessId"
            }
        }
        return [pscustomobject]@{
            Process        = $procObj
            ProcessId      = $ExplicitPid
            ProcessName    = $procObj.ProcessName
            ExecutablePath = $(if ($exePath) { $exePath } else { '(path unavailable)' })
            Mode           = $modeNote
        }
    }

    $exeFileName = [System.IO.Path]::GetFileName($TargetExePath)
    $escapedName = $exeFileName.Replace("'", "''")
    try {
        $candidates = @(Get-CimInstance -ClassName Win32_Process -Filter "Name = '$escapedName'" -Verbose:$false -ErrorAction Stop)
    } catch {
        throw "Failed to query Win32_Process via CIM ($($_.Exception.Message)). Re-run with -ProcessId <PID> to target the desktop process directly."
    }

    $matched = New-Object System.Collections.Generic.List[object]
    $skipped = New-Object System.Collections.Generic.List[string]

    foreach ($c in $candidates) {
        $candPath = Normalize-FullPath $c.ExecutablePath
        if (-not $candPath) {
            $skipped.Add("PID $($c.ProcessId): executable path inaccessible (likely elevated or another user)")
            continue
        }
        if (-not [string]::Equals($candPath, $TargetExePath, [System.StringComparison]::OrdinalIgnoreCase)) {
            $skipped.Add("PID $($c.ProcessId): different path ($candPath)")
            continue
        }
        $cls = Classify-MonolithCommandLine -CommandLine $c.CommandLine
        if (-not $cls.IsMainDesktop) {
            $skipped.Add("PID $($c.ProcessId): $($cls.Reason)")
            continue
        }
        $matched.Add([pscustomobject]@{
            ProcessId      = [int]$c.ProcessId
            ExecutablePath = $candPath
            Mode           = $cls.Mode
            CreationDate   = $c.CreationDate
        })
    }

    if ($matched.Count -eq 0) {
        $msg = "No running main desktop process found for '$TargetExePath'."
        if ($skipped.Count -gt 0) {
            $msg += "`nExcluded '$exeFileName' processes:"
            foreach ($line in $skipped) {
                $msg += "`n  - $line"
            }
        }
        $msg += "`nStart dist\Monolith.exe first, or pass -ProcessId <PID> explicitly."
        throw $msg
    }

    if ($matched.Count -gt 1) {
        $msg = "Multiple matching main desktop processes found for '$TargetExePath'. Re-run with -ProcessId <PID>:"
        foreach ($m in $matched) {
            $msg += "`n  - PID $($m.ProcessId) (mode: $($m.Mode), started: $($m.CreationDate))"
        }
        throw $msg
    }

    foreach ($line in $skipped) {
        Write-Verbose "Skipped $exeFileName -> $line"
    }

    $selected = $matched[0]
    try {
        $procObj = [System.Diagnostics.Process]::GetProcessById($selected.ProcessId)
    } catch {
        throw "Matched process PID $($selected.ProcessId) exited before profiling started."
    }

    return [pscustomobject]@{
        Process        = $procObj
        ProcessId      = $selected.ProcessId
        ProcessName    = $procObj.ProcessName
        ExecutablePath = $selected.ExecutablePath
        Mode           = $selected.Mode
    }
}

function Initialize-NativeProbe {
    $typeName = 'MonolithDesktopProfilerNative'
    if (([System.Management.Automation.PSTypeName]$typeName).Type) {
        return $true
    }
    try {
        Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class MonolithDesktopProfilerNative {
    private const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;
    public const uint GR_GDIOBJECTS = 0;
    public const uint GR_USEROBJECTS = 1;

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, int dwProcessId);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr hObject);

    [DllImport("kernel32.dll")]
    private static extern void SetLastError(uint dwErrCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetProcessTimes(
        IntPtr hProcess,
        out long lpCreationTime,
        out long lpExitTime,
        out long lpKernelTime,
        out long lpUserTime);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);

    public static IntPtr OpenQueryHandle(int pid) {
        return OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
    }

    public static void CloseQueryHandle(IntPtr handle) {
        if (handle != IntPtr.Zero) {
            CloseHandle(handle);
        }
    }

    public static long GetGuiObjectCount(IntPtr handle, uint flag) {
        if (handle == IntPtr.Zero) return -1;
        SetLastError(0);
        uint count = GetGuiResources(handle, flag);
        if (count == 0) {
            int err = Marshal.GetLastWin32Error();
            if (err != 0) return -1;
        }
        return (long)count;
    }

    public static long GetCpuTimeTicks(IntPtr handle) {
        if (handle == IntPtr.Zero) return -1;
        long creation, exit, kernel, user;
        if (!GetProcessTimes(handle, out creation, out exit, out kernel, out user)) {
            return -1;
        }
        return kernel + user;
    }
}
"@ -ErrorAction Stop
        return $true
    } catch {
        return $false
    }
}

function Read-CpuTicks {
    param(
        [System.Diagnostics.Process]$Process,
        [IntPtr]$QueryHandle,
        [bool]$NativeReady
    )
    if ($NativeReady -and $QueryHandle -ne [IntPtr]::Zero) {
        $ticks = [MonolithDesktopProfilerNative]::GetCpuTimeTicks($QueryHandle)
        if ($ticks -ge 0) { return $ticks }
    }
    try {
        return $Process.TotalProcessorTime.Ticks
    } catch {
        return $null
    }
}

function Read-GpuMemoryMiB {
    param(
        [int]$TargetPid,
        [ref]$CounterAvailable,
        [ref]$ErrorReason
    )
    if (-not $CounterAvailable.Value) {
        return [pscustomobject]@{ DedicatedMiB = $null; SharedMiB = $null; HasInstance = $false }
    }
    try {
        $instances = @(Get-CimInstance -ClassName Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory -Filter "Name LIKE 'pid_${TargetPid}_%'" -Verbose:$false -ErrorAction Stop)
    } catch {
        $CounterAvailable.Value = $false
        $ErrorReason.Value = $_.Exception.Message
        return [pscustomobject]@{ DedicatedMiB = $null; SharedMiB = $null; HasInstance = $false }
    }

    if ($instances.Count -eq 0) {
        return [pscustomobject]@{ DedicatedMiB = $null; SharedMiB = $null; HasInstance = $false }
    }

    $dedBytes = 0.0
    $shrBytes = 0.0
    $hasDed = $false
    $hasShr = $false
    foreach ($inst in $instances) {
        if ($null -ne $inst.PSObject.Properties['DedicatedUsage'] -and $null -ne $inst.DedicatedUsage) {
            $dedBytes += [double]$inst.DedicatedUsage
            $hasDed = $true
        }
        if ($null -ne $inst.PSObject.Properties['SharedUsage'] -and $null -ne $inst.SharedUsage) {
            $shrBytes += [double]$inst.SharedUsage
            $hasShr = $true
        }
    }

    return [pscustomobject]@{
        DedicatedMiB = $(if ($hasDed) { [Math]::Round($dedBytes / 1MB, 2) } else { $null })
        SharedMiB    = $(if ($hasShr) { [Math]::Round($shrBytes / 1MB, 2) } else { $null })
        HasInstance  = $true
    }
}

function Format-Nullable {
    param(
        $Value,
        [string]$Format = '0.00',
        [string]$MissingText = 'N/A'
    )
    if ($null -eq $Value) { return $MissingText }
    return ([double]$Value).ToString($Format, [System.Globalization.CultureInfo]::InvariantCulture)
}

function Format-SignedDelta {
    param(
        $Delta,
        [string]$Format = '0.00'
    )
    if ($null -eq $Delta) { return 'N/A' }
    $d = [double]$Delta
    $prefix = if ($d -ge 0) { '+' } else { '' }
    return $prefix + $d.ToString($Format, [System.Globalization.CultureInfo]::InvariantCulture)
}

function Get-MetricStats {
    param(
        [object[]]$Rows,
        [string]$PropertyName,
        [bool]$IncludeBaseline = $true
    )
    $vals = New-Object System.Collections.Generic.List[double]
    foreach ($r in $Rows) {
        if (-not $IncludeBaseline -and $r.Sample -eq 0) { continue }
        $v = $r.$PropertyName
        if ($null -ne $v) {
            $vals.Add([double]$v)
        }
    }
    if ($vals.Count -eq 0) {
        return [pscustomobject]@{
            Count = 0
            Start = $null
            End   = $null
            Delta = $null
            Min   = $null
            Avg   = $null
            Max   = $null
        }
    }
    $sum = 0.0
    $min = $vals[0]
    $max = $vals[0]
    foreach ($v in $vals) {
        $sum += $v
        if ($v -lt $min) { $min = $v }
        if ($v -gt $max) { $max = $v }
    }
    $start = $vals[0]
    $end = $vals[$vals.Count - 1]
    return [pscustomobject]@{
        Count = $vals.Count
        Start = $start
        End   = $end
        Delta = ($end - $start)
        Min   = $min
        Avg   = ($sum / $vals.Count)
        Max   = $max
    }
}

function Describe-HandleTrend {
    param(
        [object[]]$Rows,
        [string]$PropertyName,
        [double]$ElapsedSeconds
    )
    $stats = Get-MetricStats -Rows $Rows -PropertyName $PropertyName -IncludeBaseline $true
    if ($stats.Count -eq 0) {
        return 'N/A (counter unavailable)'
    }

    $vals = New-Object System.Collections.Generic.List[long]
    foreach ($r in $Rows) {
        if ($null -ne $r.$PropertyName) {
            $vals.Add([long]$r.$PropertyName)
        }
    }

    $incSteps = 0
    $decSteps = 0
    for ($i = 1; $i -lt $vals.Count; $i++) {
        if ($vals[$i] -gt $vals[$i - 1]) { $incSteps++ }
        elseif ($vals[$i] -lt $vals[$i - 1]) { $decSteps++ }
    }

    $start = [long]$stats.Start
    $end = [long]$stats.End
    $delta = $end - $start
    $min = [long]$stats.Min
    $max = [long]$stats.Max
    $peakAboveStart = $max - $start

    $label = 'flat'
    if ($delta -gt 0) {
        if ($decSteps -eq 0 -and $incSteps -gt 0) {
            $label = 'rising (monotonic)'
        } else {
            $label = 'rising'
        }
    } elseif ($delta -lt 0) {
        $label = 'falling'
    } elseif ($peakAboveStart -gt 0 -or $min -lt $start) {
        $label = "returned-to-baseline (peak +$peakAboveStart)"
    }

    $rateSuffix = ''
    if ($delta -ne 0 -and $ElapsedSeconds -ge 1.0) {
        $perMin = ($delta / $ElapsedSeconds) * 60.0
        $rateSuffix = ", rate $(Format-SignedDelta $perMin '0.0')/min"
    }

    return "$label ($start -> $end, delta $(Format-SignedDelta $delta '0'), min $min, max $max$rateSuffix)"
}

function Write-SampleRow {
    param($Row)
    $elapText = ([double]$Row.ElapsedSec).ToString('0.0', [System.Globalization.CultureInfo]::InvariantCulture) + 's'
    $cpuSys = if ($Row.Sample -eq 0) { '-' } else { Format-Nullable $Row.CpuSystemPct '0.00' 'N/A' }
    $cpuCore = if ($Row.Sample -eq 0) { '-' } else { Format-Nullable $Row.CpuSingleCorePct '0.00' 'N/A' }
    $priv = Format-Nullable $Row.PrivateMiB '0.00' 'N/A'
    $ws = Format-Nullable $Row.WorkingSetMiB '0.00' 'N/A'
    $thr = Format-Nullable $Row.Threads '0' 'N/A'
    $hndl = Format-Nullable $Row.Handles '0' 'N/A'
    $usr = Format-Nullable $Row.UserObjects '0' 'N/A'
    $gdi = Format-Nullable $Row.GdiObjects '0' 'N/A'
    $gpuDed = Format-Nullable $Row.GpuDedicatedMiB '0.00' 'N/A'
    $gpuShr = Format-Nullable $Row.GpuSharedMiB '0.00' 'N/A'

    Write-Host ("{0,7}  {1,7}  {2,7}  {3,7}  {4,7}  {5,4}  {6,5}  {7,5}  {8,5}  {9,9}  {10,9}" -f `
        $elapText, $cpuSys, $cpuCore, $priv, $ws, $thr, $hndl, $usr, $gdi, $gpuDed, $gpuShr)
}

function Write-SummaryLine {
    param(
        [string]$Label,
        $Stats,
        [string]$Format = '0.00',
        [bool]$ShowStartEnd = $true,
        [string]$Suffix = ''
    )
    if ($Stats.Count -eq 0) {
        Write-Host ("{0,-20}  {1,8}  {2,8}  {3,8}  {4,8}  {5,8}  {6,8}{7}" -f $Label, 'N/A', 'N/A', 'N/A', 'N/A', 'N/A', 'N/A', $Suffix)
        return
    }
    $sStart = if ($ShowStartEnd) { Format-Nullable $Stats.Start $Format } else { '-' }
    $sEnd = if ($ShowStartEnd) { Format-Nullable $Stats.End $Format } else { '-' }
    $sDelta = if ($ShowStartEnd) { Format-SignedDelta $Stats.Delta $Format } else { '-' }
    $sMin = Format-Nullable $Stats.Min $Format
    $avgFmt = if ($Format -eq '0') { '0.0' } else { $Format }
    $sAvg = Format-Nullable $Stats.Avg $avgFmt
    $sMax = Format-Nullable $Stats.Max $Format

    Write-Host ("{0,-20}  {1,8}  {2,8}  {3,8}  {4,8}  {5,8}  {6,8}{7}" -f $Label, $sStart, $sEnd, $sDelta, $sMin, $sAvg, $sMax, $Suffix)
}

# --- Main execution ---

$repoRoot = Split-Path -Parent $PSScriptRoot
$defaultExe = Normalize-FullPath (Join-Path $repoRoot 'dist\Monolith.exe')
$targetExe = if ([string]::IsNullOrWhiteSpace($ExecutablePath)) { $defaultExe } else { Normalize-FullPath $ExecutablePath }

$target = Resolve-TargetProcess -ExplicitPid $ProcessId -TargetExePath $targetExe
$proc = $target.Process
$targetPid = $target.ProcessId
$logicalCpus = [Environment]::ProcessorCount

$nativeReady = Initialize-NativeProbe
$queryHandle = [IntPtr]::Zero
$guiCounterAvailable = $false
$guiStatusNote = 'unavailable'
$gpuCounterAvailable = $true
$gpuErrorReason = $null
$gpuObservedInstances = 0
$cpuCounterAvailable = $true

$samples = New-Object System.Collections.Generic.List[object]
$processExited = $false

try {
    if ($nativeReady) {
        $queryHandle = [MonolithDesktopProfilerNative]::OpenQueryHandle($targetPid)
        if ($queryHandle -ne [IntPtr]::Zero) {
            $probeGdi = [MonolithDesktopProfilerNative]::GetGuiObjectCount($queryHandle, [MonolithDesktopProfilerNative]::GR_GDIOBJECTS)
            $probeUsr = [MonolithDesktopProfilerNative]::GetGuiObjectCount($queryHandle, [MonolithDesktopProfilerNative]::GR_USEROBJECTS)
            if ($probeGdi -ge 0 -and $probeUsr -ge 0) {
                $guiCounterAvailable = $true
                $guiStatusNote = 'OK'
            } else {
                $guiStatusNote = 'unavailable (GetGuiResources failed)'
            }
        } else {
            $guiStatusNote = 'unavailable (OpenProcess denied)'
        }
    } else {
        $guiStatusNote = 'unavailable (Add-Type failed)'
    }

    # Initial probe for GPU process memory counter class availability
    $gpuBaseline = Read-GpuMemoryMiB -TargetPid $targetPid -CounterAvailable ([ref]$gpuCounterAvailable) -ErrorReason ([ref]$gpuErrorReason)
    $gpuStatusNote = if (-not $gpuCounterAvailable) {
        'unavailable (CIM class missing or error)'
    } elseif ($gpuBaseline.HasInstance) {
        'OK'
    } else {
        'OK (no GPU instance yet for PID)'
    }

    $intervalCount = [int][Math]::Max(1, [Math]::Round($DurationSeconds / $IntervalSeconds))
    $actualPlannedSec = [Math]::Round($intervalCount * $IntervalSeconds, 2)

    Write-Host "Monolith Desktop Profiler (PowerShell $($PSVersionTable.PSVersion))"
    Write-Host "Target     : PID $targetPid | $($target.ExecutablePath) (mode: $($target.Mode))"
    Write-Host "Sampling   : $logicalCpus logical CPUs | Duration: ${actualPlannedSec}s | Interval: ${IntervalSeconds}s | Intervals: $intervalCount (+baseline)"
    Write-Host "Counters   : Process=OK | USER/GDI=$guiStatusNote | GPU-Mem=$gpuStatusNote"
    if (-not [string]::IsNullOrWhiteSpace($Scenario)) {
        Write-Host "Scenario   : $Scenario"
    }
    if (-not [string]::IsNullOrWhiteSpace($CsvPath)) {
        Write-Host "CSV Output : $CsvPath"
    }
    Write-Host ''

    if (-not $Quiet) {
        Write-Host ("{0,7}  {1,7}  {2,7}  {3,7}  {4,7}  {5,4}  {6,5}  {7,5}  {8,5}  {9,9}  {10,9}" -f `
            'Elap', 'CpuSys%', 'Cpu1C%', 'PrivMiB', 'WsMiB', 'Thr', 'Hndl', 'USER', 'GDI', 'GpuDedMiB', 'GpuShrMiB')
        Write-Host ("{0,7}  {1,7}  {2,7}  {3,7}  {4,7}  {5,4}  {6,5}  {7,5}  {8,5}  {9,9}  {10,9}" -f `
            '-----', '-------', '-------', '-------', '-------', '----', '-----', '-----', '-----', '---------', '---------')
    }

    # Baseline capture (Sample 0)
    $proc.Refresh()
    if ($proc.HasExited) {
        throw "Target process PID $targetPid exited before baseline sample."
    }

    $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    $startCpuTicks = Read-CpuTicks -Process $proc -QueryHandle $queryHandle -NativeReady $nativeReady
    if ($null -eq $startCpuTicks) {
        $cpuCounterAvailable = $false
    }
    $prevCpuTicks = $startCpuTicks
    $startWallTicks = $stopwatch.ElapsedTicks
    $prevWallTicks = $startWallTicks
    $lastValidCpuTicks = $startCpuTicks
    $lastValidCpuWallTicks = $startWallTicks

    $baseUser = if ($guiCounterAvailable) {
        $v = [MonolithDesktopProfilerNative]::GetGuiObjectCount($queryHandle, [MonolithDesktopProfilerNative]::GR_USEROBJECTS)
        if ($v -ge 0) { [int]$v } else { $null }
    } else { $null }
    $baseGdi = if ($guiCounterAvailable) {
        $v = [MonolithDesktopProfilerNative]::GetGuiObjectCount($queryHandle, [MonolithDesktopProfilerNative]::GR_GDIOBJECTS)
        if ($v -ge 0) { [int]$v } else { $null }
    } else { $null }

    if ($gpuBaseline.HasInstance) { $gpuObservedInstances++ }

    $baseRow = [pscustomobject]@{
        Timestamp         = (Get-Date).ToString('o')
        ElapsedSec        = 0.0
        Sample            = 0
        Scenario          = $(if ($Scenario) { $Scenario } else { '' })
        ProcessId         = $targetPid
        LogicalProcessors = $logicalCpus
        CpuSystemPct      = $null
        CpuSingleCorePct  = $null
        PrivateMiB        = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
        WorkingSetMiB     = [Math]::Round($proc.WorkingSet64 / 1MB, 2)
        Threads           = $proc.Threads.Count
        Handles           = $proc.HandleCount
        UserObjects       = $baseUser
        GdiObjects        = $baseGdi
        GpuDedicatedMiB   = $gpuBaseline.DedicatedMiB
        GpuSharedMiB      = $gpuBaseline.SharedMiB
    }
    $samples.Add($baseRow)
    if (-not $Quiet) { Write-SampleRow -Row $baseRow }

    $freq = [double][System.Diagnostics.Stopwatch]::Frequency
    for ($i = 1; $i -le $intervalCount; $i++) {
        $targetMs = $i * $IntervalSeconds * 1000.0
        $remainingMs = [int][Math]::Floor($targetMs - $stopwatch.Elapsed.TotalMilliseconds)
        if ($remainingMs -gt 0) {
            Start-Sleep -Milliseconds $remainingMs
        }

        try {
            $proc.Refresh()
            if ($proc.HasExited) {
                $processExited = $true
                break
            }
        } catch {
            $processExited = $true
            break
        }

        $nowWallTicks = $stopwatch.ElapsedTicks
        $nowCpuTicks = if ($cpuCounterAvailable) { Read-CpuTicks -Process $proc -QueryHandle $queryHandle -NativeReady $nativeReady } else { $null }

        $cpuSysPct = $null
        $cpuCorePct = $null
        $deltaWallSec = ($nowWallTicks - $prevWallTicks) / $freq
        if ($null -ne $nowCpuTicks -and $null -ne $prevCpuTicks -and $deltaWallSec -gt 0) {
            $deltaCpuSec = ($nowCpuTicks - $prevCpuTicks) / 1e7
            if ($deltaCpuSec -lt 0) { $deltaCpuSec = 0.0 }
            $rawCorePct = 100.0 * $deltaCpuSec / $deltaWallSec
            $cpuCorePct = [Math]::Round($rawCorePct, 2)
            $cpuSysPct = [Math]::Round($rawCorePct / $logicalCpus, 2)
            $lastValidCpuTicks = $nowCpuTicks
            $lastValidCpuWallTicks = $nowWallTicks
        }
        $prevCpuTicks = $nowCpuTicks
        $prevWallTicks = $nowWallTicks

        $usrCount = if ($guiCounterAvailable) {
            $v = [MonolithDesktopProfilerNative]::GetGuiObjectCount($queryHandle, [MonolithDesktopProfilerNative]::GR_USEROBJECTS)
            if ($v -ge 0) { [int]$v } else { $null }
        } else { $null }
        $gdiCount = if ($guiCounterAvailable) {
            $v = [MonolithDesktopProfilerNative]::GetGuiObjectCount($queryHandle, [MonolithDesktopProfilerNative]::GR_GDIOBJECTS)
            if ($v -ge 0) { [int]$v } else { $null }
        } else { $null }

        $gpuMem = Read-GpuMemoryMiB -TargetPid $targetPid -CounterAvailable ([ref]$gpuCounterAvailable) -ErrorReason ([ref]$gpuErrorReason)
        if ($gpuMem.HasInstance) { $gpuObservedInstances++ }

        $privMiB = $null
        $wsMiB = $null
        $thrCount = $null
        $hndlCount = $null
        try {
            $privMiB = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
            $wsMiB = [Math]::Round($proc.WorkingSet64 / 1MB, 2)
            $thrCount = $proc.Threads.Count
            $hndlCount = $proc.HandleCount
        } catch {
            if ($proc.HasExited) {
                $processExited = $true
                break
            }
        }

        $row = [pscustomobject]@{
            Timestamp         = (Get-Date).ToString('o')
            ElapsedSec        = [Math]::Round($stopwatch.Elapsed.TotalSeconds, 2)
            Sample            = $i
            Scenario          = $(if ($Scenario) { $Scenario } else { '' })
            ProcessId         = $targetPid
            LogicalProcessors = $logicalCpus
            CpuSystemPct      = $cpuSysPct
            CpuSingleCorePct  = $cpuCorePct
            PrivateMiB        = $privMiB
            WorkingSetMiB     = $wsMiB
            Threads           = $thrCount
            Handles           = $hndlCount
            UserObjects       = $usrCount
            GdiObjects        = $gdiCount
            GpuDedicatedMiB   = $gpuMem.DedicatedMiB
            GpuSharedMiB      = $gpuMem.SharedMiB
        }
        $samples.Add($row)
        if (-not $Quiet) { Write-SampleRow -Row $row }
    }
} finally {
    if ($queryHandle -ne [IntPtr]::Zero -and $nativeReady) {
        [MonolithDesktopProfilerNative]::CloseQueryHandle($queryHandle)
    }
    if ($proc) {
        $proc.Dispose()
    }
}

# --- Summary & optional CSV export ---

$rowArray = $samples.ToArray()
$recordedIntervals = [Math]::Max(0, $rowArray.Count - 1)
$totalElapsedSec = if ($rowArray.Count -gt 0) { [double]$rowArray[$rowArray.Count - 1].ElapsedSec } else { 0.0 }

Write-Host ''
if ($processExited) {
    Write-Host "Notice: Target process PID $targetPid exited early after $recordedIntervals intervals (${totalElapsedSec}s)."
}

$overallCoreText = ''
$overallSysText = ''
if ($null -ne $startCpuTicks -and $null -ne $lastValidCpuTicks -and $lastValidCpuWallTicks -gt $startWallTicks -and $recordedIntervals -gt 0) {
    $overallWallSec = ($lastValidCpuWallTicks - $startWallTicks) / [double][System.Diagnostics.Stopwatch]::Frequency
    if ($overallWallSec -gt 0) {
        $overallCpuSec = ($lastValidCpuTicks - $startCpuTicks) / 1e7
        if ($overallCpuSec -lt 0) { $overallCpuSec = 0.0 }
        $overallCore = 100.0 * $overallCpuSec / $overallWallSec
        $overallSys = $overallCore / $logicalCpus
        $overallSysText = "  (overall: $(Format-Nullable $overallSys '0.00')%)"
        $overallCoreText = "  (overall: $(Format-Nullable $overallCore '0.00')%)"
    }
}

Write-Host ("Summary ({0} intervals, {1}s elapsed, {2} logical CPUs)" -f `
    $recordedIntervals, $totalElapsedSec.ToString('0.00', [System.Globalization.CultureInfo]::InvariantCulture), $logicalCpus)
Write-Host ("{0,-20}  {1,8}  {2,8}  {3,8}  {4,8}  {5,8}  {6,8}" -f 'Metric', 'Start', 'End', 'Delta', 'Min', 'Avg', 'Max')
Write-Host ("{0,-20}  {1,8}  {2,8}  {3,8}  {4,8}  {5,8}  {6,8}" -f '--------------------', '--------', '--------', '--------', '--------', '--------', '--------')

Write-SummaryLine -Label 'CPU System (%)'      -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'CpuSystemPct'     -IncludeBaseline $false) -Format '0.00' -ShowStartEnd $false -Suffix $overallSysText
Write-SummaryLine -Label 'CPU SingleCore (%)'  -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'CpuSingleCorePct' -IncludeBaseline $false) -Format '0.00' -ShowStartEnd $false -Suffix $overallCoreText
Write-SummaryLine -Label 'Private (MiB)'       -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'PrivateMiB'       -IncludeBaseline $true)  -Format '0.00'
Write-SummaryLine -Label 'WorkingSet (MiB)'    -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'WorkingSetMiB'    -IncludeBaseline $true)  -Format '0.00'
Write-SummaryLine -Label 'Threads'             -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'Threads'          -IncludeBaseline $true)  -Format '0'
Write-SummaryLine -Label 'Handles'             -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'Handles'          -IncludeBaseline $true)  -Format '0'
Write-SummaryLine -Label 'USER Objects'        -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'UserObjects'      -IncludeBaseline $true)  -Format '0'
Write-SummaryLine -Label 'GDI Objects'         -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'GdiObjects'       -IncludeBaseline $true)  -Format '0'
Write-SummaryLine -Label 'GPU Dedicated (MiB)' -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'GpuDedicatedMiB'  -IncludeBaseline $true)  -Format '0.00'
Write-SummaryLine -Label 'GPU Shared (MiB)'    -Stats (Get-MetricStats -Rows $rowArray -PropertyName 'GpuSharedMiB'     -IncludeBaseline $true)  -Format '0.00'

Write-Host ''
Write-Host 'USER/GDI Trend:'
Write-Host "  USER : $(Describe-HandleTrend -Rows $rowArray -PropertyName 'UserObjects' -ElapsedSeconds $totalElapsedSec)"
Write-Host "  GDI  : $(Describe-HandleTrend -Rows $rowArray -PropertyName 'GdiObjects'  -ElapsedSeconds $totalElapsedSec)"

$notes = New-Object System.Collections.Generic.List[string]
if (-not $cpuCounterAvailable) {
    $notes.Add('CPU time counter was inaccessible for this process.')
}
if (-not $guiCounterAvailable) {
    $notes.Add("USER/GDI counters were unavailable ($guiStatusNote).")
}
if (-not $gpuCounterAvailable) {
    $notes.Add("GPU memory counters were unavailable ($gpuErrorReason).")
} elseif ($gpuObservedInstances -eq 0) {
    $notes.Add('GPU memory counter class is present, but no GPU process memory instance was reported for this PID.')
} elseif ($gpuObservedInstances -lt $rowArray.Count) {
    $notes.Add("GPU process memory instance was present on $gpuObservedInstances/$($rowArray.Count) samples.")
}
if ($notes.Count -gt 0) {
    Write-Host ''
    Write-Host 'Counter Notes:'
    foreach ($n in $notes) {
        Write-Host "  - $n"
    }
}

if (-not [string]::IsNullOrWhiteSpace($CsvPath)) {
    $resolvedCsv = Normalize-FullPath $CsvPath
    $csvDir = Split-Path -Parent $resolvedCsv
    if ($csvDir -and -not (Test-Path -LiteralPath $csvDir)) {
        New-Item -ItemType Directory -Path $csvDir -Force | Out-Null
    }
    $rowArray | Export-Csv -LiteralPath $resolvedCsv -NoTypeInformation -Encoding UTF8
    Write-Host ''
    Write-Host "Saved $($rowArray.Count) rows to $resolvedCsv"
}
