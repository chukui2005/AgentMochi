# Run inside DSH's workspace-write shell. Do not redirect native streams:
# PowerShell's capture pipes may be unavailable at low integrity.
[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$All,
    [string]$Base,
    [string[]]$Extra
)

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
    $checks = @('-B', 'scripts/check.py', '--offline')
    if ($All) { $checks += '--all' }
    if ($Base) { $checks += @('--base', $Base) }
    foreach ($test in $Extra) { $checks += @('--extra', $test) }
    & python @checks
    if ($LASTEXITCODE) { throw "Workspace checks failed (exit $LASTEXITCODE)" }
    if ($Release) {
        cargo +stable build --workspace --release --locked --offline --quiet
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
