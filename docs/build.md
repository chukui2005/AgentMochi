# Windows 构建

[文档目录](README.md) · [用户安装与校验](releases/distribution.md) · [打包说明](../packaging/README.md)

## Windows x64 发行构建

v0.0.27 起，打包前从仓库根目录运行 `pwsh -NoProfile -File packaging/Build-WindowsRelease.ps1`。该入口要求 Python 3.11+，使用显式 MSVC 目标、静态运行库和 PE 检查。默认输出为 `target/x86_64-pc-windows-msvc/release/agentmochi.exe`。详见[打包与隔离验收](../packaging/README.md)。

## Local development build

On Windows x64, install the stable Rust MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Run these commands in PowerShell from the repository root. Default builds embed all nine provider icons. The optional `text-marks` feature selects initials for custom builds. The build requires no account or external sprite files.

```powershell
cargo build --release --workspace --locked
.\target\release\agentmochi.exe --version
```

v0.0.22 起，公开包内置九家服务图标，使用 `agentmochi.exe --icon-license` 可查看图标许可。精灵目录和头像随程序构建，八套完整动画由用户在[设置 → 精灵](skins.md)按需安装。运行 `.\target\release\agentmochi.exe` 打开主面板。要查看本地快照，可加 `status --json`。输出可能含有别名，反馈问题时先脱敏。

## 本地检查与测试

使用 Windows 10/11 x64，安装 Visual Studio Build Tools 的“使用 C++ 的桌面开发”和 Windows SDK。通过 rustup 安装 stable-x86_64-pc-windows-msvc 及 rustfmt、clippy。

在仓库根目录打开 PowerShell，准备 Python 3.11+。首次下载依赖需要联网，无需提供服务账号。日常使用第一组命令，手工验收发行构建时再执行第二组。

```powershell
python -B scripts/check.py
```

可先用 `--plan` 查看范围。补测、依赖和全量报告见[测试说明](testing.md)。

```powershell
cargo build --release --workspace --locked
.\target\release\agentmochi.exe --version
```

最后一条命令应打印 AgentMochi 和工作区版本号。[Windows CI](../.github/workflows/windows.yml) 在干净的 runner 上执行格式、静态检查、测试和默认构建。公开包使用默认构建，另行测试可选的 `text-marks` 模式。
