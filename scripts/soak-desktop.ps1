# Repeatable read-only long-run resource soak check for Monolith Desktop.
# Built on top of scripts/profile-desktop.ps1. Compatible with Windows PowerShell 5.1.
# Never simulates input, never changes configuration, never kills processes,
# and never inspects private user data.
#
# Exit codes:
#   0 = PASS             (PID guard passed, all tracked counters valid, no sustained growth)
#   1 = ALERT            (PID guard passed, sustained growth detected on >=1 counter)
#   2 = UNKNOWN          (PID guard passed, no alerts, but >=1 tracked counter is unknown)
#   3 = PID_GUARD_FAILED (target exited early, restarted, recycled PID, or CSV integrity failed)
#   4 = ERROR            (invalid arguments, target missing/ambiguous, or runtime/IO failure)

[CmdletBinding(DefaultParameterSetName = 'Live')]
param(
    [Parameter(ParameterSetName = 'Live')]
    [Alias('Id')]
    [ValidateRange(1, 2147483647)]
    [int]$ProcessId,

    [Parameter(ParameterSetName = 'Live')]
    [ValidateSet('Auto', 'Installed', 'Staged')]
    [string]$Target = 'Auto',

    [Parameter(ParameterSetName = 'Live')]
    [string]$ExecutablePath,

    [Parameter(ParameterSetName = 'Analyze', Mandatory = $true)]
    [Alias('AnalyzeCsv', 'FromCsv')]
    [string]$InputCsv,

    [Parameter(ParameterSetName = 'Live')]
    [switch]$Smoke,

    [Parameter(ParameterSetName = 'Live')]
    [Alias('Duration', 'Seconds')]
    [ValidateRange(5, 86400)]
    [double]$DurationSeconds = 1800,

    [Parameter(ParameterSetName = 'Live')]
    [Alias('Interval')]
    [ValidateRange(0.5, 3600)]
    [double]$IntervalSeconds = 5,

    [Alias('Warmup')]
    [ValidateRange(0, 86400)]
    [double]$WarmupSeconds = 180,

    [Parameter(ParameterSetName = 'Live')]
    [Alias('Csv', 'OutputCsv')]
    [string]$CsvPath,

    [Parameter(ParameterSetName = 'Live')]
    [string]$Scenario,

    [Parameter(ParameterSetName = 'Live')]
    [switch]$ShowSamples,

    [Parameter(ParameterSetName = 'Analyze')]
    [ValidateRange(1, 2147483647)]
    [int]$ExpectedProcessId,

    [Parameter(ParameterSetName = 'Analyze')]
    [ValidateRange(1, 86400)]
    [double]$ExpectedDurationSeconds,

    [ValidateRange(3, 20)]
    [int]$RollingWindows = 5,

    [ValidateRange(0.10, 0.50)]
    [double]$EdgeWindowFraction = 0.25,

    [ValidateRange(4, 1000)]
    [int]$MinPostWarmupSamples = 6,

    [ValidateRange(0.25, 1.0)]
    [double]$MinCounterCoverage = 0.50,

    [ValidateRange(0.25, 1.0)]
    [double]$MinRisingFraction = 0.50,

    [ValidateRange(0, 1000000)]
    [double]$MaxHandlesDelta = 25,

    [ValidateRange(0, 1000000)]
    [double]$MaxGdiDelta = 10,

    [ValidateRange(0, 1000000)]
    [double]$MaxUserDelta = 10,

    [ValidateRange(0, 1048576)]
    [double]$MaxPrivateMiBDelta = 16.0,

    [ValidateRange(0, 1048576)]
    [double]$MaxGpuDedicatedMiBDelta = 16.0,

    [ValidateRange(0, 1048576)]
    [double]$MaxGpuSharedMiBDelta = 16.0
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$EXIT_PASS       = 0
$EXIT_ALERT      = 1
$EXIT_UNKNOWN    = 2
$EXIT_GUARD_FAIL = 3
$EXIT_ERROR      = 4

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
            Reason        = 'command line unavailable (likely elevated or another user)'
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

function Initialize-SoakNative {
    $typeName = 'MonolithDesktopSoakNative'
    if (([System.Management.Automation.PSTypeName]$typeName).Type) {
        return $true
    }
    try {
        Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class MonolithDesktopSoakNative {
    private const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;
    private const uint STILL_ACTIVE = 259;

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, int dwProcessId);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr hObject);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetProcessTimes(
        IntPtr hProcess,
        out long lpCreationTime,
        out long lpExitTime,
        out long lpKernelTime,
        out long lpUserTime);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetExitCodeProcess(IntPtr hProcess, out uint lpExitCode);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryFullProcessImageName(
        IntPtr hProcess,
        uint dwFlags,
        StringBuilder lpExeName,
        ref uint lpdwSize);

    public static IntPtr OpenQueryHandle(int pid) {
        return OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
    }

    public static void CloseQueryHandle(IntPtr handle) {
        if (handle != IntPtr.Zero) {
            CloseHandle(handle);
        }
    }

    public static long GetCreationFileTime(IntPtr handle) {
        if (handle == IntPtr.Zero) return -1;
        long creation, exit, kernel, user;
        if (!GetProcessTimes(handle, out creation, out exit, out kernel, out user)) {
            return -1;
        }
        return creation;
    }

    public static int IsStillActive(IntPtr handle) {
        if (handle == IntPtr.Zero) return -1;
        uint exitCode;
        if (!GetExitCodeProcess(handle, out exitCode)) {
            return -1;
        }
        return (exitCode == STILL_ACTIVE) ? 1 : 0;
    }

    public static string GetImagePath(IntPtr handle) {
        if (handle == IntPtr.Zero) return null;
        uint capacity = 1024;
        StringBuilder sb = new StringBuilder((int)capacity);
        if (!QueryFullProcessImageName(handle, 0, sb, ref capacity)) {
            return null;
        }
        return sb.ToString(0, (int)capacity);
    }
}
"@ -ErrorAction Stop
        return $true
    } catch {
        return $false
    }
}

function Get-KnownDesktopPaths {
    param([string]$RepoRoot)

    $paths = New-Object System.Collections.Generic.List[object]

    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $p = Normalize-FullPath (Join-Path $env:LOCALAPPDATA 'Programs\Monolith\Monolith.exe')
        $paths.Add([pscustomobject]@{ Path = $p; Kind = 'installed-user' })
    }
    if (-not [string]::IsNullOrWhiteSpace($env:ProgramFiles)) {
        $p = Normalize-FullPath (Join-Path $env:ProgramFiles 'Monolith\Monolith.exe')
        $paths.Add([pscustomobject]@{ Path = $p; Kind = 'installed-machine' })
    }
    $staged = Normalize-FullPath (Join-Path $RepoRoot 'dist\Monolith.exe')
    $paths.Add([pscustomobject]@{ Path = $staged; Kind = 'staged' })

    return $paths.ToArray()
}

function Capture-ProcessIdentity {
    param(
        [int]$TargetPid,
        [bool]$NativeReady,
        [IntPtr]$ExistingHandle = [IntPtr]::Zero
    )

    $ownedHandle = [IntPtr]::Zero
    $handleToUse = $ExistingHandle
    $procObj = $null
    $cimInfo = $null
    $alive = $false
    $creationFt = $null
    $startTimeUtc = $null
    $imagePath = $null
    $procName = $null

    try {
        try {
            $procObj = [System.Diagnostics.Process]::GetProcessById($TargetPid)
            $procName = $procObj.ProcessName
            $alive = (-not $procObj.HasExited)
        } catch {
            $procObj = $null
            $alive = $false
        }

        if ($NativeReady) {
            if ($handleToUse -eq [IntPtr]::Zero) {
                $ownedHandle = [MonolithDesktopSoakNative]::OpenQueryHandle($TargetPid)
                $handleToUse = $ownedHandle
            }
            if ($handleToUse -ne [IntPtr]::Zero) {
                $activeState = [MonolithDesktopSoakNative]::IsStillActive($handleToUse)
                if ($activeState -eq 1) { $alive = $true }
                elseif ($activeState -eq 0) { $alive = $false }

                $ft = [MonolithDesktopSoakNative]::GetCreationFileTime($handleToUse)
                if ($ft -gt 0) {
                    $creationFt = [long]$ft
                    $startTimeUtc = [DateTime]::FromFileTimeUtc($creationFt)
                }
                $nativePath = [MonolithDesktopSoakNative]::GetImagePath($handleToUse)
                if (-not [string]::IsNullOrWhiteSpace($nativePath)) {
                    $imagePath = Normalize-FullPath $nativePath
                }
            }
        }

        try {
            $cimInfo = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId = $TargetPid" -Verbose:$false -ErrorAction Stop
        } catch {
            $cimInfo = $null
        }

        if (-not $imagePath -and $cimInfo -and $cimInfo.ExecutablePath) {
            $imagePath = Normalize-FullPath $cimInfo.ExecutablePath
        }
        if (-not $procName -and $cimInfo -and $cimInfo.Name) {
            $procName = [System.IO.Path]::GetFileNameWithoutExtension($cimInfo.Name)
        }
        if ($null -eq $startTimeUtc -and $procObj) {
            try {
                $startTimeUtc = $procObj.StartTime.ToUniversalTime()
                $creationFt = $startTimeUtc.ToFileTimeUtc()
            } catch {
                $startTimeUtc = $null
            }
        }
        if ($null -eq $startTimeUtc -and $cimInfo -and $cimInfo.CreationDate) {
            try {
                $startTimeUtc = ([DateTime]$cimInfo.CreationDate).ToUniversalTime()
                $creationFt = $startTimeUtc.ToFileTimeUtc()
            } catch {
                $startTimeUtc = $null
            }
        }

        return [pscustomobject]@{
            ProcessId        = $TargetPid
            Alive            = $alive
            ProcessName      = $procName
            ExecutablePath   = $imagePath
            CreationFileTime = $creationFt
            StartTimeUtc     = $startTimeUtc
            CommandLine      = $(if ($cimInfo) { $cimInfo.CommandLine } else { $null })
        }
    } finally {
        if ($ownedHandle -ne [IntPtr]::Zero -and $NativeReady) {
            [MonolithDesktopSoakNative]::CloseQueryHandle($ownedHandle)
        }
        if ($procObj) {
            $procObj.Dispose()
        }
    }
}

function Resolve-SoakTarget {
    param(
        [int]$ExplicitPid,
        [string]$TargetMode,
        [string]$ExplicitExePath,
        [string]$RepoRoot,
        [bool]$NativeReady
    )

    if ($ExplicitPid -gt 0) {
        $id = Capture-ProcessIdentity -TargetPid $ExplicitPid -NativeReady $NativeReady
        if (-not $id.Alive) {
            throw "Process ID $ExplicitPid was not found or has already exited."
        }
        $modeNote = 'explicit -ProcessId'
        if ($id.ExecutablePath -and [string]::Equals([System.IO.Path]::GetFileName($id.ExecutablePath), 'Monolith.exe', [System.StringComparison]::OrdinalIgnoreCase)) {
            if ($id.CommandLine) {
                $cls = Classify-MonolithCommandLine -CommandLine $id.CommandLine
                $modeNote = if ($cls.IsMainDesktop) { "$($cls.Mode), explicit -ProcessId" } else { "$($cls.Reason), explicit -ProcessId" }
            }
        }
        return [pscustomobject]@{
            Identity   = $id
            TargetKind = 'explicit-pid'
            Mode       = $modeNote
        }
    }

    $allowedEntries = New-Object System.Collections.Generic.List[object]
    if (-not [string]::IsNullOrWhiteSpace($ExplicitExePath)) {
        $allowedEntries.Add([pscustomobject]@{
            Path = Normalize-FullPath $ExplicitExePath
            Kind = 'explicit-path'
        })
    } else {
        $known = @(Get-KnownDesktopPaths -RepoRoot $RepoRoot)
        foreach ($k in $known) {
            if ($TargetMode -eq 'Installed' -and $k.Kind -eq 'staged') { continue }
            if ($TargetMode -eq 'Staged' -and $k.Kind -ne 'staged') { continue }
            $allowedEntries.Add($k)
        }
    }

    $exeNames = New-Object System.Collections.Generic.HashSet[string] ([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($entry in $allowedEntries) {
        [void]$exeNames.Add([System.IO.Path]::GetFileName($entry.Path))
    }

    $candidates = New-Object System.Collections.Generic.List[object]
    foreach ($name in $exeNames) {
        $escaped = $name.Replace("'", "''")
        try {
            $rows = @(Get-CimInstance -ClassName Win32_Process -Filter "Name = '$escaped'" -Verbose:$false -ErrorAction Stop)
            foreach ($r in $rows) { $candidates.Add($r) }
        } catch {
            throw "Failed to query Win32_Process via CIM ($($_.Exception.Message)). Re-run with -ProcessId <PID>."
        }
    }

    $matched = New-Object System.Collections.Generic.List[object]
    $skipped = New-Object System.Collections.Generic.List[string]

    foreach ($c in $candidates) {
        $candPid = [int]$c.ProcessId
        $candPath = Normalize-FullPath $c.ExecutablePath
        if (-not $candPath -and $NativeReady) {
            $probeId = Capture-ProcessIdentity -TargetPid $candPid -NativeReady $NativeReady
            $candPath = $probeId.ExecutablePath
        }
        if (-not $candPath) {
            $skipped.Add("PID ${candPid}: executable path inaccessible (likely elevated or another user)")
            continue
        }

        $matchedEntry = $null
        foreach ($entry in $allowedEntries) {
            if ([string]::Equals($candPath, $entry.Path, [System.StringComparison]::OrdinalIgnoreCase)) {
                $matchedEntry = $entry
                break
            }
        }
        if ($null -eq $matchedEntry) {
            $skipped.Add("PID ${candPid}: different path ($candPath)")
            continue
        }

        $cls = Classify-MonolithCommandLine -CommandLine $c.CommandLine
        if (-not $cls.IsMainDesktop) {
            $skipped.Add("PID ${candPid} ($candPath): $($cls.Reason)")
            continue
        }

        $id = Capture-ProcessIdentity -TargetPid $candPid -NativeReady $NativeReady
        if (-not $id.Alive) {
            $skipped.Add("PID ${candPid}: exited during discovery")
            continue
        }

        $matched.Add([pscustomobject]@{
            Identity   = $id
            TargetKind = $matchedEntry.Kind
            Mode       = $cls.Mode
        })
    }

    if ($matched.Count -eq 0) {
        $allowedDesc = ($allowedEntries | ForEach-Object { "$($_.Path) [$($_.Kind)]" }) -join ', '
        $msg = "No running main desktop process found for target '$TargetMode' ($allowedDesc)."
        if ($skipped.Count -gt 0) {
            $msg += "`nExcluded processes:"
            foreach ($line in $skipped) {
                $msg += "`n  - $line"
            }
        }
        $msg += "`nStart Monolith desktop first, pass -ProcessId <PID> / -ExecutablePath <path>, or switch -Target (Auto|Installed|Staged)."
        $msg += "`nNote: if the installed desktop runs elevated, run PowerShell with matching privilege or pass -ProcessId explicitly."
        throw $msg
    }

    if ($matched.Count -gt 1) {
        $msg = "Multiple matching main desktop processes found. Refusing to guess; re-run with -ProcessId <PID>, -ExecutablePath, or -Target Installed|Staged:"
        foreach ($m in $matched) {
            $started = if ($m.Identity.StartTimeUtc) { $m.Identity.StartTimeUtc.ToString('o') } else { 'unknown' }
            $msg += "`n  - PID $($m.Identity.ProcessId) [$($m.TargetKind)] $($m.Identity.ExecutablePath) (mode: $($m.Mode), started UTC: $started)"
        }
        throw $msg
    }

    foreach ($line in $skipped) {
        Write-Verbose "Skipped process -> $line"
    }

    return $matched[0]
}

function Find-ReplacementDesktopProcesses {
    param(
        [string]$ExecutablePath,
        [int]$OriginalPid,
        [Nullable[DateTime]]$OriginalStartTimeUtc,
        [bool]$NativeReady
    )

    $found = New-Object System.Collections.Generic.List[object]
    if ([string]::IsNullOrWhiteSpace($ExecutablePath)) {
        return ,$found.ToArray()
    }
    $exeName = [System.IO.Path]::GetFileName($ExecutablePath)
    $escaped = $exeName.Replace("'", "''")
    try {
        $procs = @(Get-CimInstance -ClassName Win32_Process -Filter "Name = '$escaped'" -Verbose:$false -ErrorAction Stop)
    } catch {
        return ,$found.ToArray()
    }

    foreach ($p in $procs) {
        $pId = [int]$p.ProcessId
        $pPath = Normalize-FullPath $p.ExecutablePath
        if (-not $pPath -and $NativeReady) {
            $probe = Capture-ProcessIdentity -TargetPid $pId -NativeReady $NativeReady
            $pPath = $probe.ExecutablePath
        }
        if (-not $pPath -or -not [string]::Equals($pPath, $ExecutablePath, [System.StringComparison]::OrdinalIgnoreCase)) {
            continue
        }
        $cls = Classify-MonolithCommandLine -CommandLine $p.CommandLine
        if (-not $cls.IsMainDesktop) { continue }

        $pStart = $null
        if ($p.CreationDate) {
            try { $pStart = ([DateTime]$p.CreationDate).ToUniversalTime() } catch { $pStart = $null }
        }
        if ($pId -ne $OriginalPid -or ($null -ne $OriginalStartTimeUtc -and $null -ne $pStart -and [Math]::Abs(($pStart - $OriginalStartTimeUtc).TotalSeconds) -gt 1.0)) {
            $found.Add([pscustomobject]@{
                ProcessId    = $pId
                StartTimeUtc = $pStart
                Mode         = $cls.Mode
            })
        }
    }
    return ,$found.ToArray()
}

function Get-RowProperty {
    param(
        $Row,
        [string]$Name
    )
    if ($null -eq $Row) { return $null }
    $prop = $Row.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

function Try-ParseDoubleInvariant {
    param($RawValue)
    if ($null -eq $RawValue) { return $null }
    $text = ([string]$RawValue).Trim()
    if ([string]::IsNullOrWhiteSpace($text)) { return $null }
    $lower = $text.ToLowerInvariant()
    if ($lower -eq 'n/a' -or $lower -eq 'na' -or $lower -eq 'unknown' -or $lower -eq 'null' -or $lower -eq 'nan' -or $lower -eq '-') {
        return $null
    }
    $parsed = 0.0
    $ok = [double]::TryParse(
        $text,
        [System.Globalization.NumberStyles]::Float,
        [System.Globalization.CultureInfo]::InvariantCulture,
        [ref]$parsed
    )
    if (-not $ok -or [double]::IsNaN($parsed) -or [double]::IsInfinity($parsed)) {
        return $null
    }
    return $parsed
}

function Get-Median {
    param([double[]]$Values)
    if ($null -eq $Values -or $Values.Count -eq 0) { return $null }
    $copy = New-Object double[] $Values.Count
    [Array]::Copy($Values, $copy, $Values.Count)
    [Array]::Sort($copy)
    $mid = [int][Math]::Floor($copy.Count / 2)
    if (($copy.Count % 2) -eq 1) {
        return $copy[$mid]
    }
    return ($copy[$mid - 1] + $copy[$mid]) / 2.0
}

function Format-Num {
    param(
        $Value,
        [string]$Format = '0.00',
        [string]$MissingText = 'UNKNOWN'
    )
    if ($null -eq $Value) { return $MissingText }
    return ([double]$Value).ToString($Format, [System.Globalization.CultureInfo]::InvariantCulture)
}

function Format-Signed {
    param(
        $Value,
        [string]$Format = '0.00',
        [string]$MissingText = 'UNKNOWN'
    )
    if ($null -eq $Value) { return $MissingText }
    $d = [double]$Value
    $prefix = if ($d -ge 0) { '+' } else { '' }
    return $prefix + $d.ToString($Format, [System.Globalization.CultureInfo]::InvariantCulture)
}

function Test-CsvPidAndMonotonicity {
    param(
        [object[]]$Rows,
        [Nullable[int]]$ExpectedPid,
        [Nullable[double]]$ExpectedDurationSec,
        [double]$IntervalToleranceSec
    )

    $issues = New-Object System.Collections.Generic.List[string]
    $observedPids = New-Object System.Collections.Generic.List[int]
    $pidSet = New-Object System.Collections.Generic.HashSet[int]

    if ($null -eq $Rows -or $Rows.Count -eq 0) {
        $issues.Add('CSV contains no data rows.')
        return [pscustomobject]@{
            Passed       = $false
            ObservedPids = @()
            PrimaryPid   = $null
            MinElapsed   = $null
            MaxElapsed   = $null
            Issues       = $issues.ToArray()
        }
    }

    $headerProps = @($Rows[0].PSObject.Properties | ForEach-Object { $_.Name })
    $hasPidCol = ($headerProps -contains 'ProcessId')
    $hasElapsedCol = ($headerProps -contains 'ElapsedSec')
    $hasSampleCol = ($headerProps -contains 'Sample')
    $hasTsCol = ($headerProps -contains 'Timestamp')

    if (-not $hasPidCol) {
        $issues.Add('CSV is missing required ProcessId column for PID identity guard.')
    }
    if (-not $hasElapsedCol) {
        $issues.Add('CSV is missing required ElapsedSec column.')
    }

    $prevElapsed = $null
    $prevSample = $null
    $prevTs = $null
    $minElapsed = $null
    $maxElapsed = $null
    $firstPid = $null
    $pidMismatchReported = $false
    $elapsedResetReported = $false
    $sampleResetReported = $false
    $tsResetReported = $false

    for ($i = 0; $i -lt $Rows.Count; $i++) {
        $row = $Rows[$i]
        $rowNum = $i + 1

        if ($hasPidCol) {
            $pidRaw = Try-ParseDoubleInvariant (Get-RowProperty -Row $row -Name 'ProcessId')
            if ($null -eq $pidRaw -or $pidRaw -le 0 -or [Math]::Floor($pidRaw) -ne $pidRaw) {
                if (-not $pidMismatchReported) {
                    $issues.Add("Row ${rowNum}: missing or invalid ProcessId value.")
                    $pidMismatchReported = $true
                }
            } else {
                $pVal = [int]$pidRaw
                if ($pidSet.Add($pVal)) {
                    $observedPids.Add($pVal)
                }
                if ($null -eq $firstPid) {
                    $firstPid = $pVal
                } elseif ($pVal -ne $firstPid -and -not $pidMismatchReported) {
                    $issues.Add("Row ${rowNum}: ProcessId changed from $firstPid to $pVal (process restart or mixed capture).")
                    $pidMismatchReported = $true
                }
            }
        }

        if ($hasElapsedCol) {
            $elap = Try-ParseDoubleInvariant (Get-RowProperty -Row $row -Name 'ElapsedSec')
            if ($null -eq $elap -or $elap -lt 0) {
                if (-not $elapsedResetReported) {
                    $issues.Add("Row ${rowNum}: missing or negative ElapsedSec.")
                    $elapsedResetReported = $true
                }
            } else {
                if ($null -eq $minElapsed -or $elap -lt $minElapsed) { $minElapsed = $elap }
                if ($null -eq $maxElapsed -or $elap -gt $maxElapsed) { $maxElapsed = $elap }
                if ($null -ne $prevElapsed -and ($elap + 1e-6) -lt $prevElapsed -and -not $elapsedResetReported) {
                    $issues.Add("Row ${rowNum}: ElapsedSec moved backward ($prevElapsed -> $elap), indicating restart or stitched CSV.")
                    $elapsedResetReported = $true
                }
                $prevElapsed = $elap
            }
        }

        if ($hasSampleCol) {
            $smp = Try-ParseDoubleInvariant (Get-RowProperty -Row $row -Name 'Sample')
            if ($null -ne $smp) {
                if ($null -ne $prevSample -and $smp -le $prevSample -and -not $sampleResetReported) {
                    $issues.Add("Row ${rowNum}: Sample index was not strictly increasing ($prevSample -> $smp), indicating restart or duplicate rows.")
                    $sampleResetReported = $true
                }
                $prevSample = $smp
            }
        }

        if ($hasTsCol) {
            $tsText = Get-RowProperty -Row $row -Name 'Timestamp'
            if (-not [string]::IsNullOrWhiteSpace([string]$tsText)) {
                $parsedTs = [DateTimeOffset]::MinValue
                if ([DateTimeOffset]::TryParse([string]$tsText, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::RoundtripKind, [ref]$parsedTs)) {
                    if ($null -ne $prevTs -and $parsedTs -lt $prevTs.AddSeconds(-2) -and -not $tsResetReported) {
                        $issues.Add("Row ${rowNum}: Timestamp moved backward ($($prevTs.ToString('o')) -> $($parsedTs.ToString('o'))).")
                        $tsResetReported = $true
                    }
                    $prevTs = $parsedTs
                }
            }
        }
    }

    if ($observedPids.Count -gt 1) {
        $pidListText = ($observedPids.ToArray() -join ', ')
        $issues.Add("Multiple ProcessIds observed in CSV ($pidListText).")
    }

    if ($null -ne $ExpectedPid) {
        if ($null -eq $firstPid) {
            $issues.Add("Expected ProcessId $ExpectedPid, but CSV contained no valid ProcessId.")
        } elseif ($firstPid -ne $ExpectedPid) {
            $issues.Add("PID identity mismatch: expected ProcessId $ExpectedPid, CSV recorded $firstPid.")
        }
    }

    if ($null -ne $ExpectedDurationSec -and $ExpectedDurationSec -gt 0 -and $null -ne $maxElapsed) {
        $minAllowedElapsed = [Math]::Max(0.0, [Math]::Min($ExpectedDurationSec * 0.90, $ExpectedDurationSec - $IntervalToleranceSec))
        if ($maxElapsed -lt $minAllowedElapsed) {
            $issues.Add(("Captured duration too short ({0}s vs planned {1}s; min required {2}s) - target likely exited or restarted early." -f `
                (Format-Num $maxElapsed '0.0'), (Format-Num $ExpectedDurationSec '0.0'), (Format-Num $minAllowedElapsed '0.0')))
        }
    }

    return [pscustomobject]@{
        Passed       = ($issues.Count -eq 0)
        ObservedPids = $observedPids.ToArray()
        PrimaryPid   = $firstPid
        MinElapsed   = $minElapsed
        MaxElapsed   = $maxElapsed
        Issues       = $issues.ToArray()
    }
}

function Evaluate-SoakMetric {
    param(
        [object[]]$PostWarmupRows,
        [string]$ColumnName,
        [string]$Label,
        [string]$Format,
        [double]$ThresholdDelta,
        [int]$TargetRollingWindows,
        [double]$EdgeFraction,
        [int]$MinSamples,
        [double]$MinCoverage,
        [double]$MinRisingFrac
    )

    $totalPost = if ($null -eq $PostWarmupRows) { 0 } else { $PostWarmupRows.Count }

    if ($totalPost -eq 0) {
        return [pscustomobject]@{
            ColumnName      = $ColumnName
            Label           = $Label
            Format          = $Format
            Status          = 'UNKNOWN'
            Reason          = 'no post-warmup samples available'
            ValidCount      = 0
            TotalPostCount  = 0
            CoveragePct     = 0.0
            EarlyMedian     = $null
            LateMedian      = $null
            MedianDelta     = $null
            RatePerHour     = $null
            ThresholdDelta  = $ThresholdDelta
            RollingMedians  = @()
            RisingSteps     = 0
            FallingSteps    = 0
            TotalSteps      = 0
            TailDelta       = $null
            Trend           = 'unknown'
        }
    }

    $hasColumn = ($null -ne $PostWarmupRows[0].PSObject.Properties[$ColumnName])
    if (-not $hasColumn) {
        return [pscustomobject]@{
            ColumnName      = $ColumnName
            Label           = $Label
            Format          = $Format
            Status          = 'UNKNOWN'
            Reason          = "CSV column '$ColumnName' is missing"
            ValidCount      = 0
            TotalPostCount  = $totalPost
            CoveragePct     = 0.0
            EarlyMedian     = $null
            LateMedian      = $null
            MedianDelta     = $null
            RatePerHour     = $null
            ThresholdDelta  = $ThresholdDelta
            RollingMedians  = @()
            RisingSteps     = 0
            FallingSteps    = 0
            TotalSteps      = 0
            TailDelta       = $null
            Trend           = 'unknown'
        }
    }

    $validPoints = New-Object System.Collections.Generic.List[object]
    $edgeSlotCount = [int][Math]::Max(2, [Math]::Floor($totalPost * $EdgeFraction))
    if ($edgeSlotCount -gt [int][Math]::Floor($totalPost / 2)) {
        $edgeSlotCount = [int][Math]::Max(1, [Math]::Floor($totalPost / 2))
    }
    $earlySlotValid = 0
    $lateSlotValid = 0

    for ($i = 0; $i -lt $totalPost; $i++) {
        $r = $PostWarmupRows[$i]
        $val = Try-ParseDoubleInvariant (Get-RowProperty -Row $r -Name $ColumnName)
        $elap = Try-ParseDoubleInvariant (Get-RowProperty -Row $r -Name 'ElapsedSec')
        if ($null -ne $val -and $null -ne $elap) {
            $validPoints.Add([pscustomobject]@{
                ElapsedSec = $elap
                Value      = $val
            })
            if ($i -lt $edgeSlotCount) { $earlySlotValid++ }
            if ($i -ge ($totalPost - $edgeSlotCount)) { $lateSlotValid++ }
        }
    }

    $k = $validPoints.Count
    $coverage = $k / [double]$totalPost
    $coveragePct = [Math]::Round($coverage * 100.0, 1)

    if ($k -eq 0) {
        return [pscustomobject]@{
            ColumnName      = $ColumnName
            Label           = $Label
            Format          = $Format
            Status          = 'UNKNOWN'
            Reason          = "counter unavailable (0/$totalPost valid post-warmup samples)"
            ValidCount      = 0
            TotalPostCount  = $totalPost
            CoveragePct     = 0.0
            EarlyMedian     = $null
            LateMedian      = $null
            MedianDelta     = $null
            RatePerHour     = $null
            ThresholdDelta  = $ThresholdDelta
            RollingMedians  = @()
            RisingSteps     = 0
            FallingSteps    = 0
            TotalSteps      = 0
            TailDelta       = $null
            Trend           = 'unknown'
        }
    }

    if ($k -lt $MinSamples) {
        return [pscustomobject]@{
            ColumnName      = $ColumnName
            Label           = $Label
            Format          = $Format
            Status          = 'UNKNOWN'
            Reason          = "insufficient valid post-warmup samples ($k < min $MinSamples)"
            ValidCount      = $k
            TotalPostCount  = $totalPost
            CoveragePct     = $coveragePct
            EarlyMedian     = $null
            LateMedian      = $null
            MedianDelta     = $null
            RatePerHour     = $null
            ThresholdDelta  = $ThresholdDelta
            RollingMedians  = @()
            RisingSteps     = 0
            FallingSteps    = 0
            TotalSteps      = 0
            TailDelta       = $null
            Trend           = 'unknown'
        }
    }

    if ($coverage -lt $MinCoverage) {
        return [pscustomobject]@{
            ColumnName      = $ColumnName
            Label           = $Label
            Format          = $Format
            Status          = 'UNKNOWN'
            Reason          = ("counter coverage too low ({0}/{1} = {2}% < {3}%)" -f $k, $totalPost, (Format-Num $coveragePct '0.0'), (Format-Num ($MinCoverage * 100.0) '0.0'))
            ValidCount      = $k
            TotalPostCount  = $totalPost
            CoveragePct     = $coveragePct
            EarlyMedian     = $null
            LateMedian      = $null
            MedianDelta     = $null
            RatePerHour     = $null
            ThresholdDelta  = $ThresholdDelta
            RollingMedians  = @()
            RisingSteps     = 0
            FallingSteps    = 0
            TotalSteps      = 0
            TailDelta       = $null
            Trend           = 'unknown'
        }
    }

    if ($earlySlotValid -lt 2 -or $lateSlotValid -lt 2) {
        return [pscustomobject]@{
            ColumnName      = $ColumnName
            Label           = $Label
            Format          = $Format
            Status          = 'UNKNOWN'
            Reason          = "counter dropped out in early/late window (early valid=$earlySlotValid, late valid=$lateSlotValid; need >=2 each)"
            ValidCount      = $k
            TotalPostCount  = $totalPost
            CoveragePct     = $coveragePct
            EarlyMedian     = $null
            LateMedian      = $null
            MedianDelta     = $null
            RatePerHour     = $null
            ThresholdDelta  = $ThresholdDelta
            RollingMedians  = @()
            RisingSteps     = 0
            FallingSteps    = 0
            TotalSteps      = 0
            TailDelta       = $null
            Trend           = 'unknown'
        }
    }

    # Build uniform non-overlapping-endpoint rolling windows across valid post-warmup points.
    # Window 0 = Early window; Window (R-1) = Late window.
    $windowSize = [int][Math]::Max(2, [Math]::Floor($k * $EdgeFraction))
    $maxNonOverlap = [int][Math]::Floor($k / 2)
    if ($windowSize -gt $maxNonOverlap) {
        $windowSize = $maxNonOverlap
    }

    $maxPossibleWindows = ($k - $windowSize) + 1
    $effectiveWindows = [int][Math]::Min($TargetRollingWindows, $maxPossibleWindows)
    if ($effectiveWindows -lt 3) {
        $effectiveWindows = 3
        if ($maxPossibleWindows -lt 3) {
            $effectiveWindows = $maxPossibleWindows
        }
    }

    $rolling = New-Object System.Collections.Generic.List[object]
    $maxStart = $k - $windowSize
    for ($wIdx = 0; $wIdx -lt $effectiveWindows; $wIdx++) {
        $startIdx = if ($effectiveWindows -gt 1) {
            [int][Math]::Round($wIdx * ($maxStart / [double]($effectiveWindows - 1)))
        } else {
            0
        }
        $sliceVals = New-Object double[] $windowSize
        for ($j = 0; $j -lt $windowSize; $j++) {
            $sliceVals[$j] = $validPoints[$startIdx + $j].Value
        }
        $startElap = $validPoints[$startIdx].ElapsedSec
        $endElap = $validPoints[$startIdx + $windowSize - 1].ElapsedSec
        $rolling.Add([pscustomobject]@{
            Index           = $wIdx
            Count           = $windowSize
            StartElapsedSec = $startElap
            EndElapsedSec   = $endElap
            MidElapsedSec   = ($startElap + $endElap) / 2.0
            Median          = (Get-Median -Values $sliceVals)
        })
    }

    $rollingArr = $rolling.ToArray()
    $earlyMed = $rollingArr[0].Median
    $lateMed = $rollingArr[$rollingArr.Count - 1].Median
    $medianDelta = $lateMed - $earlyMed
    $spanSec = $rollingArr[$rollingArr.Count - 1].MidElapsedSec - $rollingArr[0].MidElapsedSec
    $ratePerHour = if ($spanSec -gt 0) { ($medianDelta / $spanSec) * 3600.0 } else { $null }

    $eps = 1e-9
    $totalSteps = [Math]::Max(0, $rollingArr.Count - 1)
    $risingSteps = 0
    $fallingSteps = 0
    for ($s = 1; $s -lt $rollingArr.Count; $s++) {
        $stepDiff = $rollingArr[$s].Median - $rollingArr[$s - 1].Median
        if ($stepDiff -gt $eps) { $risingSteps++ }
        elseif ($stepDiff -lt -$eps) { $fallingSteps++ }
    }

    $midIdx = [int][Math]::Floor(($rollingArr.Count - 1) / 2)
    $tailDelta = $lateMed - $rollingArr[$midIdx].Median
    $minRisingNeeded = [int][Math]::Ceiling($totalSteps * $MinRisingFrac)
    if ($minRisingNeeded -lt 1 -and $totalSteps -gt 0) { $minRisingNeeded = 1 }

    $exceedsThreshold = if ($ThresholdDelta -gt 0) {
        ($medianDelta -ge $ThresholdDelta)
    } else {
        ($medianDelta -gt $eps)
    }

    $isSustained = $exceedsThreshold -and ($totalSteps -gt 0) -and ($risingSteps -ge $minRisingNeeded) -and ($risingSteps -gt $fallingSteps) -and ($tailDelta -gt $eps)

    $status = 'OK'
    $trend = 'flat'
    $reason = ''

    if ($isSustained) {
        $status = 'ALERT'
        if ($fallingSteps -eq 0 -and $risingSteps -eq $totalSteps) {
            $trend = 'sustained-growth (monotonic)'
        } else {
            $trend = 'sustained-growth'
        }
        $reason = ("early median {0} -> late median {1} (delta {2} >= {3}; rolling rising {4}/{5}, falling {6}, tail delta {7})" -f `
            (Format-Num $earlyMed $Format), (Format-Num $lateMed $Format), (Format-Signed $medianDelta $Format), `
            (Format-Num $ThresholdDelta $Format), $risingSteps, $totalSteps, $fallingSteps, (Format-Signed $tailDelta $Format))
    } elseif ($exceedsThreshold) {
        $status = 'OK'
        if ($tailDelta -le $eps) {
            $trend = 'step-plateau (not sustained)'
        } else {
            $trend = 'non-sustained-shift'
        }
    } elseif ($medianDelta -lt -$eps) {
        $status = 'OK'
        $trend = 'falling'
    } elseif ($medianDelta -gt $eps) {
        $status = 'OK'
        $trend = 'within-threshold'
    } else {
        $status = 'OK'
        $trend = 'flat'
    }

    return [pscustomobject]@{
        ColumnName      = $ColumnName
        Label           = $Label
        Format          = $Format
        Status          = $status
        Reason          = $reason
        ValidCount      = $k
        TotalPostCount  = $totalPost
        CoveragePct     = $coveragePct
        EarlyMedian     = $earlyMed
        LateMedian      = $lateMed
        MedianDelta     = $medianDelta
        RatePerHour     = $ratePerHour
        ThresholdDelta  = $ThresholdDelta
        RollingMedians  = @($rollingArr | ForEach-Object { $_.Median })
        RisingSteps     = $risingSteps
        FallingSteps    = $fallingSteps
        TotalSteps      = $totalSteps
        TailDelta       = $tailDelta
        Trend           = $trend
    }
}

function Get-ContextMetricSummary {
    param(
        [object[]]$Rows,
        [string]$ColumnName,
        [string]$Format = '0.00'
    )
    if ($null -eq $Rows -or $Rows.Count -eq 0) { return 'N/A' }
    if ($null -eq $Rows[0].PSObject.Properties[$ColumnName]) { return 'N/A' }
    $vals = New-Object System.Collections.Generic.List[double]
    $maxVal = $null
    foreach ($r in $Rows) {
        $v = Try-ParseDoubleInvariant (Get-RowProperty -Row $r -Name $ColumnName)
        if ($null -ne $v) {
            $vals.Add($v)
            if ($null -eq $maxVal -or $v -gt $maxVal) { $maxVal = $v }
        }
    }
    if ($vals.Count -eq 0) { return 'N/A' }
    $med = Get-Median -Values $vals.ToArray()
    return ("med {0} / max {1}" -f (Format-Num $med $Format), (Format-Num $maxVal $Format))
}

# --- Main execution ---

$exitCode = $EXIT_ERROR
$guardHandle = [IntPtr]::Zero
$nativeReady = $false

try {
    $repoRoot = Split-Path -Parent $PSScriptRoot
    $profileScript = Join-Path $PSScriptRoot 'profile-desktop.ps1'
    $isAnalyze = ($PSCmdlet.ParameterSetName -eq 'Analyze')

    $resolvedCsvPath = $null
    $effectiveDuration = $DurationSeconds
    $effectiveInterval = $IntervalSeconds
    $effectiveWarmup = $WarmupSeconds
    $warmupAutoNote = ''
    $effectiveScenario = $Scenario

    $identityBefore = $null
    $identityAfter = $null
    $targetKind = 'offline-csv'
    $targetModeText = 'offline CSV analysis'
    $guardIssues = New-Object System.Collections.Generic.List[string]
    $replacementProcs = @()
    $liveProcessStayedAlive = $null

    if (-not $isAnalyze) {
        if (-not (Test-Path -LiteralPath $profileScript -PathType Leaf)) {
            throw "Required profiler script not found at '$profileScript'."
        }

        if ($Smoke) {
            if (-not $PSBoundParameters.ContainsKey('DurationSeconds')) { $effectiveDuration = 60 }
            if (-not $PSBoundParameters.ContainsKey('IntervalSeconds')) { $effectiveInterval = 2 }
            if (-not $PSBoundParameters.ContainsKey('WarmupSeconds'))   { $effectiveWarmup = 10 }
        } else {
            if (-not $PSBoundParameters.ContainsKey('WarmupSeconds')) {
                $effectiveWarmup = [Math]::Round($effectiveDuration * 0.10, 2)
                if ($PSBoundParameters.ContainsKey('DurationSeconds')) {
                    $warmupAutoNote = ' (auto 10%)'
                }
            }
        }

        if ($effectiveInterval -gt $effectiveDuration) {
            throw "IntervalSeconds ($effectiveInterval) must be <= DurationSeconds ($effectiveDuration)."
        }
        if ($effectiveWarmup -ge $effectiveDuration) {
            throw "WarmupSeconds ($effectiveWarmup) must be strictly less than DurationSeconds ($effectiveDuration)."
        }

        $plannedPostSec = $effectiveDuration - $effectiveWarmup
        $plannedPostSamples = [int][Math]::Floor($plannedPostSec / $effectiveInterval) + 1
        if ($plannedPostSamples -lt $MinPostWarmupSamples) {
            throw "Planned post-warmup sample count ($plannedPostSamples from ${plannedPostSec}s / ${effectiveInterval}s) is below MinPostWarmupSamples ($MinPostWarmupSamples). Increase DurationSeconds, reduce WarmupSeconds/IntervalSeconds, or lower MinPostWarmupSamples."
        }

        if ([string]::IsNullOrWhiteSpace($effectiveScenario)) {
            $effectiveScenario = if ($Smoke) { 'soak-smoke' } else { 'soak' }
        }

        $nativeReady = Initialize-SoakNative
        $resolvedTarget = Resolve-SoakTarget -ExplicitPid $ProcessId -TargetMode $Target -ExplicitExePath $ExecutablePath -RepoRoot $repoRoot -NativeReady $nativeReady
        $identityBefore = $resolvedTarget.Identity
        $targetKind = $resolvedTarget.TargetKind
        $targetModeText = $resolvedTarget.Mode
        $targetPid = $identityBefore.ProcessId

        if ([string]::IsNullOrWhiteSpace($CsvPath)) {
            $defaultDir = Join-Path $env:TEMP 'monolith-soak'
            $stamp = (Get-Date).ToString('yyyyMMdd-HHmmss')
            $modeTag = if ($Smoke) { 'smoke' } else { 'soak' }
            $resolvedCsvPath = Normalize-FullPath (Join-Path $defaultDir ("monolith-${modeTag}-${stamp}-pid${targetPid}.csv"))
        } else {
            $resolvedCsvPath = Normalize-FullPath $CsvPath
        }

        if ($nativeReady) {
            $guardHandle = [MonolithDesktopSoakNative]::OpenQueryHandle($targetPid)
        }

        Write-Host "Monolith Desktop Resource Soak Check (PowerShell $($PSVersionTable.PSVersion))"
        Write-Host "Mode       : $(if ($Smoke) { 'Live smoke' } else { 'Live soak' }) (read-only via scripts/profile-desktop.ps1)"
        Write-Host "Target     : PID $targetPid [$targetKind] | $(if ($identityBefore.ExecutablePath) { $identityBefore.ExecutablePath } else { '(path unavailable)' }) (mode: $targetModeText)"
        Write-Host "Identity   : StartTimeUtc=$(if ($identityBefore.StartTimeUtc) { $identityBefore.StartTimeUtc.ToString('o') } else { 'unknown' })"
        Write-Host "Schedule   : Duration=${effectiveDuration}s | Interval=${effectiveInterval}s | Warmup=${effectiveWarmup}s${warmupAutoNote} | RollingWindows=$RollingWindows"
        Write-Host "CSV Path   : $resolvedCsvPath"
        Write-Host ''

        $profileArgs = @{
            ProcessId       = $targetPid
            DurationSeconds = $effectiveDuration
            IntervalSeconds = $effectiveInterval
            CsvPath         = $resolvedCsvPath
            Scenario        = $effectiveScenario
        }
        if (-not $ShowSamples) {
            $profileArgs['Quiet'] = $true
        }

        $profileError = $null
        try {
            & $profileScript @profileArgs
        } catch {
            $profileError = $_.Exception.Message
        }

        # Verify explicit PID identity & liveness immediately after profiling completes.
        if ($nativeReady -and $guardHandle -ne [IntPtr]::Zero) {
            $activeFlag = [MonolithDesktopSoakNative]::IsStillActive($guardHandle)
            if ($activeFlag -eq 1) {
                $liveProcessStayedAlive = $true
            } elseif ($activeFlag -eq 0) {
                $liveProcessStayedAlive = $false
                $guardIssues.Add("Original process PID $targetPid exited during soak (verified via held process handle).")
            }
        }

        $identityAfter = Capture-ProcessIdentity -TargetPid $targetPid -NativeReady $nativeReady
        if (-not $identityAfter.Alive) {
            if ($liveProcessStayedAlive -ne $false) {
                $liveProcessStayedAlive = $false
                $guardIssues.Add("Target PID $targetPid is no longer running after soak.")
            }
        } else {
            if ($null -eq $liveProcessStayedAlive) {
                $liveProcessStayedAlive = $true
            }
            if ($null -ne $identityBefore.CreationFileTime -and $null -ne $identityAfter.CreationFileTime) {
                if ($identityBefore.CreationFileTime -ne $identityAfter.CreationFileTime) {
                    $liveProcessStayedAlive = $false
                    $guardIssues.Add(("PID recycling/restart detected on PID {0}: StartTimeUtc changed from {1} to {2}." -f `
                        $targetPid, $identityBefore.StartTimeUtc.ToString('o'), $identityAfter.StartTimeUtc.ToString('o')))
                }
            }
            if ($identityBefore.ExecutablePath -and $identityAfter.ExecutablePath) {
                if (-not [string]::Equals($identityBefore.ExecutablePath, $identityAfter.ExecutablePath, [System.StringComparison]::OrdinalIgnoreCase)) {
                    $liveProcessStayedAlive = $false
                    $guardIssues.Add("PID $targetPid executable path changed from '$($identityBefore.ExecutablePath)' to '$($identityAfter.ExecutablePath)'.")
                }
            }
        }

        if ($liveProcessStayedAlive -eq $false) {
            $replacementProcs = @(Find-ReplacementDesktopProcesses -ExecutablePath $identityBefore.ExecutablePath -OriginalPid $targetPid -OriginalStartTimeUtc $identityBefore.StartTimeUtc -NativeReady $nativeReady)
            foreach ($rp in $replacementProcs) {
                $rpStart = if ($rp.StartTimeUtc) { $rp.StartTimeUtc.ToString('o') } else { 'unknown' }
                $guardIssues.Add("Replacement desktop process detected after exit: PID $($rp.ProcessId) (mode: $($rp.Mode), started UTC: $rpStart).")
            }
        }

        if ($profileError) {
            if ($guardIssues.Count -gt 0) {
                $guardIssues.Add("Profiler stopped with error: $profileError")
            } else {
                throw "profile-desktop.ps1 failed: $profileError"
            }
        }
    } else {
        $resolvedCsvPath = Normalize-FullPath $InputCsv
        if (-not (Test-Path -LiteralPath $resolvedCsvPath -PathType Leaf)) {
            throw "Input CSV file not found: '$resolvedCsvPath'."
        }
    }

    # --- Load & validate CSV ---
    $csvRows = @()
    if ($resolvedCsvPath -and (Test-Path -LiteralPath $resolvedCsvPath -PathType Leaf)) {
        $csvRows = @(Import-Csv -LiteralPath $resolvedCsvPath)
    } else {
        if ($guardIssues.Count -gt 0) {
            $guardIssues.Add("Profiler did not produce CSV output at '$resolvedCsvPath'.")
        } else {
            throw "Expected CSV file was not produced at '$resolvedCsvPath'."
        }
    }

    $expectedPidForCsv = $null
    $expectedDurForCsv = $null
    $intervalTolerance = 5.0
    if (-not $isAnalyze) {
        $expectedPidForCsv = [int]$identityBefore.ProcessId
        $expectedDurForCsv = [double]$effectiveDuration
        $intervalTolerance = [Math]::Max(5.0, 2.0 * $effectiveInterval)
    } else {
        if ($PSBoundParameters.ContainsKey('ExpectedProcessId')) {
            $expectedPidForCsv = [int]$ExpectedProcessId
        }
        if ($PSBoundParameters.ContainsKey('ExpectedDurationSeconds')) {
            $expectedDurForCsv = [double]$ExpectedDurationSeconds
        }
    }

    $csvGuard = Test-CsvPidAndMonotonicity -Rows $csvRows -ExpectedPid $expectedPidForCsv -ExpectedDurationSec $expectedDurForCsv -IntervalToleranceSec $intervalTolerance
    foreach ($issue in $csvGuard.Issues) {
        $guardIssues.Add($issue)
    }
    $pidGuardPassed = ($guardIssues.Count -eq 0)

    # Determine warmup for offline Analyze mode when user did not explicitly specify -WarmupSeconds
    if ($isAnalyze) {
        if (-not $PSBoundParameters.ContainsKey('WarmupSeconds')) {
            if ($null -ne $csvGuard.MaxElapsed -and $csvGuard.MaxElapsed -gt 0) {
                $effectiveWarmup = [Math]::Round($csvGuard.MaxElapsed * 0.10, 2)
                $warmupAutoNote = ' (auto 10%)'
            } else {
                $effectiveWarmup = 0.0
                $warmupAutoNote = ' (auto)'
            }
        }
    }

    # Filter post-warmup rows
    $postWarmupRows = New-Object System.Collections.Generic.List[object]
    $warmupRowCount = 0
    foreach ($r in $csvRows) {
        $elap = Try-ParseDoubleInvariant (Get-RowProperty -Row $r -Name 'ElapsedSec')
        if ($null -eq $elap) { continue }
        if ($elap + 1e-9 -ge $effectiveWarmup) {
            $postWarmupRows.Add($r)
        } else {
            $warmupRowCount++
        }
    }
    $postArr = $postWarmupRows.ToArray()

    # Evaluate the 6 tracked resource metrics (Handles, GDI, USER, Private, GPU Dedicated, GPU Shared)
    $metricSpecs = @(
        [pscustomobject]@{ Column = 'Handles';         Label = 'Handles';             Format = '0';    Threshold = $MaxHandlesDelta }
        [pscustomobject]@{ Column = 'GdiObjects';      Label = 'GDI Objects';         Format = '0';    Threshold = $MaxGdiDelta }
        [pscustomobject]@{ Column = 'UserObjects';     Label = 'USER Objects';        Format = '0';    Threshold = $MaxUserDelta }
        [pscustomobject]@{ Column = 'PrivateMiB';      Label = 'Private (MiB)';       Format = '0.00'; Threshold = $MaxPrivateMiBDelta }
        [pscustomobject]@{ Column = 'GpuDedicatedMiB'; Label = 'GPU Dedicated (MiB)'; Format = '0.00'; Threshold = $MaxGpuDedicatedMiBDelta }
        [pscustomobject]@{ Column = 'GpuSharedMiB';    Label = 'GPU Shared (MiB)';    Format = '0.00'; Threshold = $MaxGpuSharedMiBDelta }
    )

    $results = New-Object System.Collections.Generic.List[object]
    foreach ($spec in $metricSpecs) {
        $res = Evaluate-SoakMetric `
            -PostWarmupRows $postArr `
            -ColumnName $spec.Column `
            -Label $spec.Label `
            -Format $spec.Format `
            -ThresholdDelta $spec.Threshold `
            -TargetRollingWindows $RollingWindows `
            -EdgeFraction $EdgeWindowFraction `
            -MinSamples $MinPostWarmupSamples `
            -MinCoverage $MinCounterCoverage `
            -MinRisingFrac $MinRisingFraction
        $results.Add($res)
    }
    $resultArr = $results.ToArray()

    $alerts = @($resultArr | Where-Object { $_.Status -eq 'ALERT' })
    $unknowns = @($resultArr | Where-Object { $_.Status -eq 'UNKNOWN' })

    # Determine final verdict & exit code
    if (-not $pidGuardPassed) {
        $verdict = 'PID_GUARD_FAILED'
        $exitCode = $EXIT_GUARD_FAIL
    } elseif ($alerts.Count -gt 0) {
        $verdict = 'ALERT'
        $exitCode = $EXIT_ALERT
    } elseif ($unknowns.Count -gt 0) {
        $verdict = 'UNKNOWN'
        $exitCode = $EXIT_UNKNOWN
    } else {
        $verdict = 'PASS'
        $exitCode = $EXIT_PASS
    }

    # --- Render summary report ---
    Write-Host ''
    Write-Host '========================================================================================'
    Write-Host 'Monolith Desktop Soak Summary'
    Write-Host '========================================================================================'
    if ($isAnalyze) {
        Write-Host "Mode       : Offline CSV analysis (PowerShell $($PSVersionTable.PSVersion))"
        Write-Host "CSV Path   : $resolvedCsvPath"
        $csvPidsText = if ($csvGuard.ObservedPids.Count -gt 0) { $csvGuard.ObservedPids -join ', ' } else { 'none' }
        Write-Host "CSV PID(s) : $csvPidsText$(if ($null -ne $expectedPidForCsv) { " (expected: $expectedPidForCsv)" } else { '' })"
    } else {
        Write-Host "Mode       : $(if ($Smoke) { 'Live smoke' } else { 'Live soak' }) [$targetKind]"
        Write-Host "CSV Path   : $resolvedCsvPath"
        Write-Host "Target     : PID $($identityBefore.ProcessId) | $(if ($identityBefore.ExecutablePath) { $identityBefore.ExecutablePath } else { '(path unavailable)' })"
    }
    $actualSpanText = if ($null -ne $csvGuard.MaxElapsed) { "$(Format-Num $csvGuard.MaxElapsed '0.0')s" } else { 'N/A' }
    Write-Host ("Samples    : total={0} | warmup={1} (<{2}s{3}) | post-warmup={4} | elapsed={5}" -f `
        $csvRows.Count, $warmupRowCount, (Format-Num $effectiveWarmup '0.##'), $warmupAutoNote, $postArr.Count, $actualSpanText)
    Write-Host ("Windows    : rolling={0} | edge-fraction={1}% | min-rising={2}% | min-coverage={3}%" -f `
        $RollingWindows, (Format-Num ($EdgeWindowFraction * 100.0) '0'), (Format-Num ($MinRisingFraction * 100.0) '0'), (Format-Num ($MinCounterCoverage * 100.0) '0'))
    Write-Host ''

    Write-Host ("PID Identity & Restart Guard : {0}" -f $(if ($pidGuardPassed) { 'PASS' } else { 'FAIL' }))
    if (-not $isAnalyze) {
        $startBefore = if ($identityBefore.StartTimeUtc) { $identityBefore.StartTimeUtc.ToString('o') } else { 'unknown' }
        $startAfter = if ($identityAfter -and $identityAfter.StartTimeUtc) { $identityAfter.StartTimeUtc.ToString('o') } else { 'exited/unknown' }
        Write-Host "  Live PID   : $($identityBefore.ProcessId) | stayed-alive=$(if ($liveProcessStayedAlive) { 'yes' } else { 'no' }) | StartTimeUtc before=$startBefore | after=$startAfter"
    }
    if ($pidGuardPassed) {
        Write-Host "  CSV Check  : single PID ($($csvGuard.PrimaryPid)), monotonic Sample/ElapsedSec, coverage OK"
    } else {
        foreach ($g in $guardIssues) {
            Write-Host "  [FAIL] $g"
        }
    }

    Write-Host ''
    Write-Host ("{0,-20}  {1,-7}  {2,8}  {3,8}  {4,8}  {5,9}  {6,7}  {7,9}  {8}" -f `
        'Metric', 'Status', 'EarlyMed', 'LateMed', 'Delta', 'Rate/hr', 'Thresh', 'Valid', 'Trend')
    Write-Host ("{0,-20}  {1,-7}  {2,8}  {3,8}  {4,8}  {5,9}  {6,7}  {7,9}  {8}" -f `
        '--------------------', '-------', '--------', '--------', '--------', '---------', '-------', '---------', '----------------------------')

    foreach ($r in $resultArr) {
        $earlyStr = if ($r.Status -eq 'UNKNOWN') { 'UNKNOWN' } else { Format-Num $r.EarlyMedian $r.Format }
        $lateStr  = if ($r.Status -eq 'UNKNOWN') { 'UNKNOWN' } else { Format-Num $r.LateMedian $r.Format }
        $deltaStr = if ($r.Status -eq 'UNKNOWN') { 'UNKNOWN' } else { Format-Signed $r.MedianDelta $r.Format }
        $rateFmt  = if ($r.Format -eq '0') { '0.0' } else { '0.00' }
        $rateStr  = if ($r.Status -eq 'UNKNOWN' -or $null -eq $r.RatePerHour) { 'N/A' } else { Format-Signed $r.RatePerHour $rateFmt }
        $thrStr   = '+' + (Format-Num $r.ThresholdDelta $r.Format)
        $validStr = "$($r.ValidCount)/$($r.TotalPostCount)"
        Write-Host ("{0,-20}  {1,-7}  {2,8}  {3,8}  {4,8}  {5,9}  {6,7}  {7,9}  {8}" -f `
            $r.Label, $r.Status, $earlyStr, $lateStr, $deltaStr, $rateStr, $thrStr, $validStr, $r.Trend)
    }

    Write-Host ''
    Write-Host 'Rolling Window Medians (post-warmup):'
    foreach ($r in $resultArr) {
        if ($r.Status -eq 'UNKNOWN') {
            Write-Host ("  {0,-20}: UNKNOWN ({1})" -f $r.Label, $r.Reason)
        } else {
            $seq = ($r.RollingMedians | ForEach-Object { Format-Num $_ $r.Format }) -join ' -> '
            Write-Host ("  {0,-20}: {1}  [rising {2}/{3}, falling {4}, tail {5}]" -f `
                $r.Label, $seq, $r.RisingSteps, $r.TotalSteps, $r.FallingSteps, (Format-Signed $r.TailDelta $r.Format))
        }
    }

    if ($postArr.Count -gt 0) {
        $cpuSysCtx = Get-ContextMetricSummary -Rows $postArr -ColumnName 'CpuSystemPct' -Format '0.00'
        $wsCtx     = Get-ContextMetricSummary -Rows $postArr -ColumnName 'WorkingSetMiB' -Format '0.00'
        $thrCtx    = Get-ContextMetricSummary -Rows $postArr -ColumnName 'Threads' -Format '0'
        Write-Host ''
        Write-Host "Context (post-warmup, non-gating): CpuSystem%=$cpuSysCtx | WorkingSetMiB=$wsCtx | Threads=$thrCtx"
    }

    if ($alerts.Count -gt 0) {
        Write-Host ''
        Write-Host 'Sustained Growth Alerts:'
        foreach ($a in $alerts) {
            Write-Host "  [ALERT] $($a.Label): $($a.Reason)"
        }
    }

    if ($unknowns.Count -gt 0) {
        Write-Host ''
        Write-Host 'Unknown Counters:'
        foreach ($u in $unknowns) {
            Write-Host "  [UNKNOWN] $($u.Label): $($u.Reason)"
        }
    }

    Write-Host ''
    Write-Host "Verdict    : $verdict (exit $exitCode)"
    Write-Host '========================================================================================'
} catch {
    Write-Host ''
    Write-Host "ERROR: $($_.Exception.Message)"
    Write-Host "Verdict    : ERROR (exit $EXIT_ERROR)"
    $exitCode = $EXIT_ERROR
} finally {
    if ($guardHandle -ne [IntPtr]::Zero -and $nativeReady) {
        [MonolithDesktopSoakNative]::CloseQueryHandle($guardHandle)
    }
}

exit $exitCode
