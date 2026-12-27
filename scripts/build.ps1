[CmdletBinding()]
param(
    [switch]$Check,
    [switch]$StageOnly,
    [switch]$DebugBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $oldPath, $oldFlags = $env:PATH, $env:RUSTFLAGS
    $tcRoot = Join-Path $env:USERPROFILE ".rustup\toolchains\stable-x86_64-pc-windows-gnu"
    $tcBin = Join-Path $tcRoot "bin"
    $rustlibBin = Join-Path $tcRoot "lib\rustlib\x86_64-pc-windows-gnu\bin"
    $llvmAr = Join-Path $rustlibBin "llvm-ar.exe"

    if (-not (Test-Path $llvmAr)) {
        throw "Missing llvm-ar.exe at $llvmAr. Ensure rustup component llvm-tools is installed for stable-x86_64-pc-windows-gnu."
    }

    # Keep llvm-dlltool.exe at a stable path under target/ so Cargo incremental cache stays warm.
    $toolsDir = Join-Path $repoRoot "target\tools"
    New-Item -ItemType Directory -Force -Path $toolsDir | Out-Null
    $dlltool = Join-Path $toolsDir "llvm-dlltool.exe"
    if (-not (Test-Path $dlltool) -or ((Get-Item $dlltool).Length -ne (Get-Item $llvmAr).Length)) {
        Copy-Item -Force $llvmAr $dlltool
    }

    $env:PATH = "$tcBin;$rustlibBin;$env:PATH"
    $env:RUSTFLAGS = "-C dlltool=$dlltool -C linker=rust-lld.exe -C linker-flavor=ld.lld -C link-self-contained=yes"

    if ($Check) {
        cargo fmt --all --check
        if ($LASTEXITCODE) { throw "Format check failed" }
        python protocol/generate.py --check
        if ($LASTEXITCODE) { throw "Wire contract check failed" }
        python -m unittest discover -s tools -p 'test_*.py'
        if ($LASTEXITCODE) { throw "OTA tests failed" }
        cargo clippy --locked -p monolith-ai -p monolith-bridge -p smooth-shell -p smooth-platform -p smooth-compose -p smooth-motion -p smooth-shapes -p smooth-core --no-deps --all-targets -- -D warnings
        if ($LASTEXITCODE) { throw "Desktop or shared library lint failed" }
        cargo test --workspace --locked
        if ($LASTEXITCODE) { throw "Tests failed" }
    }
    $buildArgs = @("build", "--locked", "--workspace")
    if (-not $DebugBuild) { $buildArgs += "--release" }
    cargo @buildArgs
    if ($LASTEXITCODE) { throw "Build failed" }
    if (-not $DebugBuild -and -not $StageOnly) {
        New-Item -ItemType Directory -Force -Path dist | Out-Null
        Copy-Item -LiteralPath target\release\monolith.exe -Destination dist\Monolith.exe -Force
    }
} finally {
    $env:PATH, $env:RUSTFLAGS = $oldPath, $oldFlags
    Pop-Location
}
