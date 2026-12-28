# Check an unsigned, unpublishable candidate. No signing key or GitHub token.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OutputDir,
    [string]$TargetDir = $env:CARGO_TARGET_DIR,
    [string]$MakeNsis = (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'NSIS\makensis.exe')
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if (!$TargetDir) { $TargetDir = Join-Path $root 'target' }
$release = Join-Path $TargetDir 'x86_64-pc-windows-msvc\release'
$binary = (Resolve-Path -LiteralPath (Join-Path $release 'agentmochi.exe')).Path
$icon = Get-ChildItem -Path "$release\build\agentmochi-cli-*\out\mochi.ico" -File |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (!$icon) { throw 'Missing application icon' }
$compiler = (Resolve-Path -LiteralPath $MakeNsis).Path
$folder = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
Push-Location -LiteralPath $root
try {
    & python -B packaging/build_release.py --ci-candidate --folder $folder --binary $binary --icon $icon.FullName --makensis $compiler
    if ($LASTEXITCODE) { throw 'Candidate packaging failed' }
    & python -B packaging/beta.py --candidate --folder $folder --trusted $binary
    if ($LASTEXITCODE) { throw 'Candidate verification failed' }
} finally {
    Pop-Location
}
