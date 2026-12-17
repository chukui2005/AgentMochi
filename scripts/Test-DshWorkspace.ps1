# Run inside DSH's workspace-write shell. Do not redirect native streams:
# PowerShell's capture pipes may be unavailable at low integrity.
[CmdletBinding()]
param([switch]$Release)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previousTarget = $env:CARGO_TARGET_DIR
$previousCount = $env:GIT_CONFIG_COUNT
Push-Location -LiteralPath $root
try {
    # DSH can pass the count and values but filter ALL numbered key names.
    # A partial key list should still fail so we never discard a usable key.
    if (($previousCount -as [int]) -gt 0 -and
        -not (Get-ChildItem Env:GIT_CONFIG_KEY_*)) {
        Remove-Item Env:GIT_CONFIG_COUNT
    }
    $env:CARGO_TARGET_DIR = Join-Path $root '.dsh-target'
    if ((Test-Path -LiteralPath $env:CARGO_TARGET_DIR) -and
        ((Get-Item -LiteralPath $env:CARGO_TARGET_DIR -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected link at .dsh-target'
    }
    Get-Location
    git branch --show-current
    if ($LASTEXITCODE) { throw 'Git check failed' }
    cargo fmt --all -- --check
    if ($LASTEXITCODE) { throw 'Formatting check failed' }
    cargo clippy --workspace --all-targets --locked --offline --quiet -- -D warnings
    if ($LASTEXITCODE) { throw 'Clippy failed' }
    cargo test --workspace --locked --offline --quiet
    if ($LASTEXITCODE) { throw 'Tests failed' }
    if ($Release) {
        cargo build --workspace --release --locked --offline --quiet
        if ($LASTEXITCODE) { throw 'Release build failed' }
        & (Join-Path $env:CARGO_TARGET_DIR 'release/agentmochi.exe') --version
        if ($LASTEXITCODE) { throw 'Release smoke test failed' }
    }
    Write-Output 'DSH workspace checks passed'
}
finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:GIT_CONFIG_COUNT = $previousCount
    Pop-Location
}
