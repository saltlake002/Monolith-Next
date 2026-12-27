[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('ds', 'gemini')][string]$Owner,
    [ValidateSet('Status', 'Check', 'Export')][string]$Mode = 'Status'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$Owner = $Owner.ToLowerInvariant()
$files = @(
    'crates/shell/src/views/island.rs'
    'crates/shell/src/views/island/telemetry.rs'
    'crates/core/src/stash.rs'
    'crates/shell/src/views/clips.rs'
    'crates/shell/src/views/clips/preview.rs'
    'crates/core/tests/next_stash.rs'
)
if ($Owner -eq 'gemini') {
    $files = @('docs/next/prototypes/index.html', 'docs/next/prototypes/acceptance.md')
    foreach ($page in 'capture','arrival','pins','clipboard','preferences','island') {
        $files += "docs/next/prototypes/$page/index.html", "docs/next/prototypes/$page/notes.md"
    }
}

function Invoke-HandoffGit {
    & git --no-optional-locks @args
    if ($LASTEXITCODE -ne 0) { throw "git failed ($LASTEXITCODE) $args" }
}

Push-Location -LiteralPath $root
$originalIndex = $env:GIT_INDEX_FILE
$tempIndex = $null
try {
    $head = Invoke-HandoffGit rev-parse --verify HEAD
    $branch = Invoke-HandoffGit branch --show-current
    Write-Host "Root $root | branch $branch | owner $Owner | base $head"
    if ($branch -ne 'next') { throw 'Expected branch next. Do not switch branches in a shared directory.' }
    $available = @($files | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf })
    if ($Mode -eq 'Status') {
        foreach ($file in $files) {
            $state = if (Test-Path -LiteralPath $file -PathType Leaf) { 'exists' } else { 'new   ' }
            Write-Host "$state  $file"
        }
        if ($available.Count) { Invoke-HandoffGit status --short --untracked-files=all -- $available }
        return
    }
    if ($Mode -eq 'Check') {
        if ($Owner -eq 'ds') {
            & "$PSScriptRoot\build.ps1" -Check -CheckGlass -DebugBuild -StageOnly
        } else {
            & node "$PSScriptRoot\check-prototypes.mjs"
            if ($LASTEXITCODE -ne 0) { throw 'Prototype checks failed. See the filenames above.' }
        }
        return
    }

    # Compose a patch from the named files, including untracked additions, without
    # changing shared staging, HEAD, the working tree or a previously exported patch.
    if (-not $available.Count) { throw 'No deliverables yet.' }
    $dir = Join-Path $root 'target\handoff'
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $id = [guid]::NewGuid().ToString('N')
    $tempIndex = Join-Path $dir "$id.index"
    $env:GIT_INDEX_FILE = $tempIndex
    Invoke-HandoffGit read-tree $head
    Invoke-HandoffGit add -- $available
    $names = @(Invoke-HandoffGit diff --no-renames --cached --name-only $head --)
    if (-not $names.Count) { throw 'No allowed changes since HEAD. Check git log; do not redo committed work.' }
    foreach ($file in $names) {
        if ($file -cnotin $files) { throw "Unexpected path $file" }
    }
    Invoke-HandoffGit diff --cached --check $head --
    $patch = Join-Path $dir "$Owner-$($head.Substring(0,10))-$id.patch"
    Invoke-HandoffGit diff --cached --binary --full-index --no-renames "--output=$patch" $head --
    Invoke-HandoffGit read-tree $head
    Invoke-HandoffGit apply --check --cached -- $patch
    if ((Invoke-HandoffGit rev-parse HEAD) -ne $head) { throw 'HEAD moved during export. Recheck the owned paths and export again.' }
    $names | ForEach-Object { Write-Host "included  $_" }
    Write-Host "Verified $patch"
} finally {
    $env:GIT_INDEX_FILE = $originalIndex
    if ($tempIndex -and (Test-Path -LiteralPath $tempIndex -PathType Leaf)) {
        Remove-Item -LiteralPath $tempIndex
    }
    Pop-Location
}
