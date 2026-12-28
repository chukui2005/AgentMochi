#requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Releases,
    [string]$Trusted26,
    [string]$Trusted27,
    [switch]$RunInDisposableVM,
    [string]$Report
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$stage = 'platform'
$result = [ordered]@{
    schema = 1; utc = [datetime]::UtcNow.ToString('o')
    mode = $(if ($RunInDisposableVM) { 'disposable-vm' } else { 'preflight' })
    os = $null; upgrade = 'not-run'; vcruntime140 = $false
    artifacts = @(); passed = @(); failure = $null; ok = $false
}

function Confirm-Test([bool]$Value, [string]$Code) {
    if (!$Value) { throw "test-$Code" }
}

function Enter-Stage([string]$Next) {
    $result.passed += $script:stage
    $script:stage = $Next
}

function Get-Bundle([string]$Version, [string]$Pin) {
    $folder = Join-Path $releaseRoot "v$Version"
    $base = "AgentMochi-v$Version-windows-x64"
    $sums = Join-Path $folder 'SHA256SUMS'
    Confirm-Test (Test-Path -LiteralPath $sums -PathType Leaf) 'missing-manifest'
    $stream = [IO.File]::OpenRead($sums)
    try {
        Confirm-Test ($stream.Length -le 65536) 'oversize-manifest'
        $digest = (Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash
        if ($RunInDisposableVM -or $Pin) {
            Confirm-Test ($Pin -match '^[a-f0-9]{64}$' -and $digest -eq $Pin) 'untrusted-manifest'
        }
        $stream.Position = 0
        $lines = ([IO.StreamReader]::new($stream)).ReadToEnd() -split '\r?\n'
    } finally { $stream.Dispose() }

    $info = [ordered]@{ version = $Version; sums = $digest; pinned = [bool]$Pin }
    $bundle = @{}
    foreach ($kind in 'setup','zip') {
        $name = if ($kind -eq 'setup') { "$base-setup.exe" } else { "$base.zip" }
        $file = Join-Path $folder $name
        $entries = @($lines | Where-Object { $_ -cmatch ('^[0-9a-fA-F]{64}  ' + [regex]::Escape($name) + '$') })
        Confirm-Test ($entries.Count -eq 1) "invalid-$kind-entry"
        Confirm-Test (Test-Path -LiteralPath $file -PathType Leaf) "missing-$kind"
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash
        Confirm-Test ($hash -eq $entries[0].Substring(0,64)) "$kind-hash"
        $info[$kind] = $hash
        $bundle[$kind] = $file
    }
    Confirm-Test ([Diagnostics.FileVersionInfo]::GetVersionInfo($bundle.setup).ProductVersion -eq $Version) 'installer-version'
    $zip = [IO.Compression.ZipFile]::OpenRead($bundle.zip)
    try {
        $files = @($zip.Entries | ForEach-Object { $_.FullName } | Sort-Object)
        Confirm-Test (($files -join '|') -ceq 'agentmochi.exe|LICENSE|README.md') 'zip-layout'
        $entry = $zip.GetEntry('agentmochi.exe')
        Confirm-Test ($entry.Length -gt 0 -and $entry.Length -le 64MB) 'invalid-binary-size'
        $stream = $entry.Open()
        try { $info.binary = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
        finally { $stream.Dispose() }
    } finally { $zip.Dispose() }
    $result.artifacts += $info
    $bundle.info = $info
    return $bundle
}

function Test-StartupEntry {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    if (!$key) { return $false }
    try { return $key.GetValueNames() -contains 'AgentMochi' } finally { $key.Dispose() }
}

function Invoke-Binary([string]$Path, [string]$CommandLine) {
    $start = [Diagnostics.ProcessStartInfo]::new($Path, $CommandLine)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        $null = $process.StandardError.ReadToEndAsync()
        Confirm-Test ($process.WaitForExit(60000)) 'process-timeout'
        Confirm-Test ($process.ExitCode -eq 0) "exit-$($process.ExitCode)"
        Confirm-Test ($output.Wait(10000)) 'stdout-timeout'
        return $output.Result.Trim()
    } finally { $process.Dispose() }
}

function Test-Tray([string]$Path) {
    $start = [Diagnostics.ProcessStartInfo]::new($Path, 'tray')
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $process = [Diagnostics.Process]::Start($start)
    try {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            Confirm-Test (!$process.HasExited) 'tray-exited-early'
            $window = [MochiTrayQA]::OwnedWindow($process.Id)
            if ($window -ne [IntPtr]::Zero) { break }
            Start-Sleep -Milliseconds 100
        } while ($timer.ElapsedMilliseconds -lt 15000)
        Confirm-Test ($window -ne [IntPtr]::Zero) 'tray-timeout'
        Start-Sleep -Seconds 1
        Confirm-Test (!$process.HasExited -and [MochiTrayQA]::OwnedWindow($process.Id) -eq $window) 'tray-unstable'
        Confirm-Test ([MochiTrayQA]::PostMessageW($window, 16, [IntPtr]::Zero, [IntPtr]::Zero)) 'tray-close'
        Confirm-Test ($process.WaitForExit(15000) -and $process.ExitCode -eq 0) 'tray-shutdown'
    } finally { $process.Dispose() }
}

function Install-Bundle($Bundle) {
    Confirm-Test ((Get-FileHash -LiteralPath $Bundle.setup).Hash -eq $Bundle.info.setup) 'changed-installer'
    # NSIS requires an unquoted /D= path in final position.
    $null = Invoke-Binary $Bundle.setup "/S /D=$target"
    $arp = Get-ItemProperty -LiteralPath $registration
    Confirm-Test ($arp.InstallLocation -eq $target -and $arp.DisplayVersion -eq $Bundle.info.version) 'registration'
    Confirm-Test ($arp.QuietUninstallString -eq ('"' + $uninstaller + '" /S')) 'uninstall-command'
    Confirm-Test (Test-Path -LiteralPath (Join-Path $menu 'AgentMochi.lnk') -PathType Leaf) 'shortcut'
    Confirm-Test (!(Test-StartupEntry)) 'unexpected-autostart'
    Confirm-Test ((Get-FileHash -LiteralPath $exe).Hash -eq $Bundle.info.binary) 'installed-image'
    Confirm-Test ((Invoke-Binary $exe '--version') -eq "AgentMochi $($Bundle.info.version)") 'installed-version'
}

function Uninstall-Bundle {
    $sentinel = Join-Path $target 'unrelated.keep'
    if (!(Test-Path -LiteralPath $sentinel)) { [IO.File]::WriteAllText($sentinel, 'preserve') }
    $null = Invoke-Binary $uninstaller '/S'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $left = @(Get-ChildItem -Force -LiteralPath $target)
        if ($left.Count -eq 1 -and !(Test-Path -LiteralPath $registration) -and !(Test-Path -LiteralPath $menu)) { break }
        Start-Sleep -Milliseconds 200
    } while ($timer.ElapsedMilliseconds -lt 30000)
    Confirm-Test ($left.Count -eq 1 -and [IO.File]::ReadAllText($sentinel) -eq 'preserve') 'uninstall-files'
    Confirm-Test (!(Test-Path -LiteralPath $registration) -and !(Test-Path -LiteralPath $menu) -and !(Test-StartupEntry)) 'uninstall-registration'
    Confirm-Test ((Get-FileHash -LiteralPath $config).Hash -eq $original) 'profile-changed'
}

function Invoke-GuestTest {
    $machine = Get-CimInstance -ClassName Win32_ComputerSystem
    Confirm-Test ($machine.Model -match 'Virtual Machine|VirtualBox|VMware|QEMU|KVM|Parallels|Standard PC \(i440FX|Standard PC \(Q35') 'unrecognized-guest'
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    Confirm-Test (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) 'elevated-shell'
    Confirm-Test ([bool](Get-Process -Name explorer -ErrorAction SilentlyContinue)) 'missing-explorer'
    Confirm-Test (!(Get-Process -Name agentmochi -ErrorAction SilentlyContinue)) 'existing-process'

    $registration = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\AgentMochi'
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $profileDir = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'AgentMochi'
    $menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'AgentMochi'
    $target = Join-Path $local 'Programs\AgentMochi 测试'
    $exe = Join-Path $target 'agentmochi.exe'
    $uninstaller = Join-Path $target 'AgentMochi-uninstall.exe'
    $old = Join-Path $target 'agentmochi.previous.exe'
    $homePrefix = [Environment]::GetFolderPath('UserProfile').TrimEnd('\') + '\'
    foreach ($path in @($profileDir, $target, $menu)) {
        Confirm-Test ($path.StartsWith($homePrefix, [StringComparison]::OrdinalIgnoreCase)) 'external-profile'
    }
    Confirm-Test ($local -eq $env:LOCALAPPDATA -and $profileDir -eq (Join-Path $env:APPDATA 'AgentMochi')) 'redirected-profile'
    foreach ($path in @($registration, $profileDir, $menu, $target, "$local\AgentMochi", "$local\Programs\AgentMochi")) {
        Confirm-Test (!(Test-Path -LiteralPath $path)) 'existing-install-or-data'
    }
    Confirm-Test (!(Test-StartupEntry)) 'existing-autostart'
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class MochiTrayQA {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern IntPtr FindWindow(string cls, string name);
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")]
    public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    public static IntPtr OwnedWindow(int expected) {
        IntPtr hwnd = FindWindow("AgentMochiTrayWindow", null);
        uint pid;
        return hwnd != IntPtr.Zero && GetWindowThreadProcessId(hwnd, out pid) != 0
            && pid == (uint)expected ? hwnd : IntPtr.Zero;
    }
}
'@

    Enter-Stage 'clean-install-27'
    Install-Bundle $v27
    Enter-Stage 'clean-launch-27'
    Test-Tray $exe
    $config = Join-Path $profileDir 'config.json'
    if (!(Test-Path -LiteralPath $config)) { $null = Invoke-Binary $exe 'config init' }
    $null = Invoke-Binary $exe 'account add deepseek OfflineQA'
    Confirm-Test ((Invoke-Binary $exe 'account list') -match 'OfflineQA') 'missing-local-account'
    $original = (Get-FileHash -LiteralPath $config).Hash
    Enter-Stage 'clean-uninstall-27'
    Uninstall-Bundle

    if (!$result.vcruntime140) {
        $result.upgrade = 'skipped-no-vcruntime140'
        return
    }
    $result.upgrade = 'failed'
    Enter-Stage 'bundle-26'
    $v26 = Get-Bundle '0.0.26' $Trusted26
    Enter-Stage 'install-26'
    Install-Bundle $v26
    Enter-Stage 'launch-26'
    Test-Tray $exe
    Enter-Stage 'upgrade-27'
    Install-Bundle $v27
    Confirm-Test ((Get-FileHash -LiteralPath $old).Hash -eq $v26.info.binary) 'rollback-image'
    Confirm-Test ((Invoke-Binary $exe 'account list') -match 'OfflineQA') 'missing-local-account'
    Enter-Stage 'launch-27'
    Test-Tray $exe

    Enter-Stage 'rollback-26'
    $null = Invoke-Binary $uninstaller "/S /ROLLBACK _?=$target"
    Confirm-Test ((Get-FileHash -LiteralPath $exe).Hash -eq $v26.info.binary) 'rollback-image'
    Confirm-Test ((Get-ItemProperty -LiteralPath $registration).DisplayVersion -eq '0.0.26') 'rollback-registration'
    Confirm-Test ((Invoke-Binary $exe 'account list') -match 'OfflineQA') 'missing-local-account'
    Enter-Stage 'reinstall-27'
    Install-Bundle $v27
    Enter-Stage 'uninstall-27'
    Uninstall-Bundle
    $result.upgrade = 'passed'
}

try {
    $os = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $arch = (Get-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
    $result.os = [ordered]@{ build = "$($os.CurrentBuildNumber).$($os.UBR)"; architecture = $arch; installation = $os.InstallationType }
    Confirm-Test ([Environment]::Is64BitProcess -and $arch -eq 'AMD64' -and [int]$os.CurrentBuildNumber -ge 22000 -and $os.InstallationType -eq 'Client') 'unsupported-windows'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $result.vcruntime140 = Test-Path -LiteralPath (Join-Path ([Environment]::SystemDirectory) 'VCRUNTIME140.dll') -PathType Leaf
    $releaseRoot = (Resolve-Path -LiteralPath $Releases).ProviderPath
    Confirm-Test ($releaseRoot -match '^[A-Za-z]:\\' -and [IO.DriveInfo]::new([IO.Path]::GetPathRoot($releaseRoot)).DriveType -ne 'Network') 'nonlocal-packages'
    if (!$RunInDisposableVM -and $result.vcruntime140) {
        Enter-Stage 'bundle-26'
        $null = Get-Bundle '0.0.26' $Trusted26
    }
    Enter-Stage 'bundle-27'
    $v27 = Get-Bundle '0.0.27' $Trusted27
    if ($RunInDisposableVM) {
        if ($result.vcruntime140) { Confirm-Test ($Trusted26 -match '^[a-f0-9]{64}$') 'missing-baseline-pin' }
        Enter-Stage 'clean-guest'
        Invoke-GuestTest
    }
    $result.passed += $stage
    $result.ok = $true
} catch {
    $message = $_.Exception.Message
    $reason = if ($message -cmatch '^test-([a-z0-9-]+)$') { $Matches[1] } else { $_.Exception.GetType().Name }
    $result.failure = @{ stage = $stage; reason = $reason }
}
$json = $result | ConvertTo-Json -Depth 5
if ($Report) {
    try {
        $file = [IO.File]::Open($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Report), 'CreateNew', 'Write', 'None')
        try {
            $bytes = [Text.Encoding]::UTF8.GetBytes($json)
            $file.Write($bytes,0,$bytes.Length)
        } finally { $file.Dispose() }
    } catch {
        $result.failure = @{ stage = 'report'; reason = 'cannot-create-report' }
        $result.ok = $false
        $json = $result | ConvertTo-Json -Depth 5
    }
}
Write-Output $json
if (!$result.ok) { exit 1 }
