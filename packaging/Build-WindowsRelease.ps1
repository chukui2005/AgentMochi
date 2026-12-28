# Build the self-contained client only. This script never signs or publishes.
[CmdletBinding()]
param(
    [string]$TargetDir = $env:CARGO_TARGET_DIR,
    [ValidateRange(1,128)][int]$Jobs = 4
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if (!$TargetDir) { $TargetDir = Join-Path $root 'target' }
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
$triple = 'x86_64-pc-windows-msvc'
$saved = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath $root
try {
    # Pass an explicit target so host-side proc macros do not inherit +crt-static.
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$env:USERPROFILE=/user"
        "--remap-path-prefix=$root=/src"
        '-Ctarget-feature=+crt-static'
    ) -join [char]31
    & cargo build --release --locked --target $triple --workspace -j $Jobs --target-dir $TargetDir
    if ($LASTEXITCODE) { throw 'Release build failed.' }
    $output = Join-Path $TargetDir "$triple\release"
    $binary = Join-Path $output 'agentmochi.exe'
    & python -B packaging/check_windows_compat.py $binary
    if ($LASTEXITCODE) { throw 'Windows compatibility check failed.' }
    $icon = Get-ChildItem -Path "$output\build\agentmochi-cli-*\out\mochi.ico" -File |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (!$icon) { throw 'Missing Windows application icon.' }
    Write-Host "Client   $binary"
    Write-Host "Icon     $($icon.FullName)"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $saved
    Pop-Location
}
