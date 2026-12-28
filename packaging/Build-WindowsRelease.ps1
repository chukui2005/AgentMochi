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
    # Cargo owns the intermediate directory layout. Read this build's OUT_DIR,
    # including when Cargo reports a cached build script, instead of guessing it.
    $cli = & cargo pkgid --locked -p agentmochi-cli
    if ($LASTEXITCODE -or !$cli) { throw 'Cannot identify the CLI package.' }
    $buildDirs = @(
        & cargo build --release --locked --target $triple --workspace -j $Jobs --target-dir $TargetDir --message-format=json-render-diagnostics |
            Where-Object { $_ -match '"build-script-executed"' } |
            ForEach-Object {
                $event = $_ | ConvertFrom-Json
                if ($event.reason -eq 'build-script-executed' -and $event.package_id -ceq $cli) {
                    $event.out_dir
                }
            }
    )
    if ($LASTEXITCODE) { throw 'Release build failed.' }
    $output = Join-Path $TargetDir "$triple\release"
    $binary = Join-Path $output 'agentmochi.exe'
    & python -B packaging/check_windows_compat.py $binary
    if ($LASTEXITCODE) { throw 'Windows compatibility check failed.' }
    $version = (Get-Item -LiteralPath $binary).VersionInfo
    if (!$version.ProductVersion -or $version.IsPreRelease -ne $version.ProductVersion.StartsWith('0.0.')) {
        throw 'Windows version resource does not match release channel.'
    }
    if ($buildDirs.Count -ne 1 -or !$buildDirs[0]) { throw 'Missing or ambiguous CLI build directory.' }
    $generated = Join-Path $buildDirs[0] 'mochi.ico'
    $icon = Copy-Item -LiteralPath $generated -Destination (Join-Path $output 'mochi.ico') -Force -PassThru
    if (!$icon -or !$icon.Length) { throw 'Missing Windows application icon.' }
    Write-Host "Client   $binary"
    Write-Host "Icon     $($icon.FullName)"
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $saved
    Pop-Location
}
