# AgentMochi Windows 打包

[用户安装与回退](../docs/releases/distribution.md) · [NSIS 编译参数](https://nsis.sourceforge.io/Docs/Chapter3.html) · [WinGet 清单](https://learn.microsoft.com/windows/package-manager/package/manifest) · [清单验证](https://learn.microsoft.com/windows/package-manager/winget/validate)

## 构建

使用可信的 Windows x64 源码目录、Rust MSVC 和 Windows SDK。打包额外需要 Python 3.11+、[NSIS](https://nsis.sourceforge.io/Download) 与 WinGet，仅用于制作和验证发布文件。v0.0.20 测试环境使用 Python 3.13.3、cryptography 46.0.3、PyYAML 6.0.3、NSIS 3.13 和 WinGet 1.30.320。请先准备好同版本的 `docs/releases/vX.Y.Z.md`，指定本机真实的编译器路径和一份可信的上一版程序。

```powershell
python -m pip install -r packaging/requirements.txt
cargo fmt --all -- --check
cargo test --locked --workspace --features agentmochi-windows/text-marks
cargo clippy --locked --workspace --all-targets --features agentmochi-windows/text-marks -- -D warnings
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=/user" + [char]31 + "--remap-path-prefix=$($PWD.Path)=/src"
cargo build --locked --workspace --release --features agentmochi-windows/text-marks
$icon = Get-ChildItem 'target/release/build/agentmochi-cli-*/out/mochi.ico' |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
$nsis = (Get-Command makensis.exe).Source
$binary = 'target/release/agentmochi.exe'
$previous = 'target/releases/v0.0.19/agentmochi.exe'
$folder = 'target/releases/v0.0.20'
python -B packaging/build_release.py --folder $folder --binary $binary --makensis $nsis --icon $icon --qa --baseline $previous
```

如设置了 `CARGO_TARGET_DIR`，请相应调整示例路径。公开构建仅打包可分发的文字标记与占位素材，禁止把本机的用户配置、密钥、授权记录、外部皮肤或未核准资产放进发布目录。图标和 EXE 版本资源由 Rust 构建脚本生成。

## 身份与校验

- 普通贡献者无需私钥。上面的命令默认不签名，也不会上传任何文件。使用空的输出目录，避免混入旧文件。每次重新编译 NSIS 后必须重新计算摘要和签名。
- 发布者仅在持有项目原密钥的可信账户下给上述打包命令增加 `--sign`。`packaging/update-key.pub` 是客户端固定的公钥。私钥由当前用户的 [Windows DPAPI](https://learn.microsoft.com/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) 加密，保存在仓库外的 `%LOCALAPPDATA%\AgentMochiRelease\ed25519-user.dpapi`。禁止提交、发布或共享该文件。按账户恢复策略保护签名环境，单独复制密文不足以保证换机恢复。签名操作只在可信本机执行，不能对未审查的构建使用生产密钥。
- `init-key` 仅用于新项目首次创建根密钥。当前项目已有信任根，禁止覆盖。变更密钥需要先设计受信任的迁移流程。旧客户端无法直接信任任意新公钥。
- 构建端用 [cryptography Ed25519](https://cryptography.io/en/latest/hazmat/primitives/asymmetric/ed25519/) 对清单的原始字节签名。客户端用 [ring Ed25519](https://docs.rs/ring/latest/ring/signature/static.ED25519.html) 验证。清单包含两个包的固定通道、平台、版本、长度与 SHA-256。下载地址由客户端按仓库、版本和文件名构造。

签名后在可信目录执行以下命令。`check_artifacts.py` 验证下载文件时只运行 `--trusted` 和 `--previous` 指定的已知程序，不运行待验证目录里的安装器。可重复传入多个 `--previous`。

```powershell
python -B packaging/check_artifacts.py --folder $folder --trusted $binary --previous $previous
python -B packaging/smoke_registration.py --work $folder --makensis $nsis --icon $icon --baseline $previous --binary $binary
```

## 范围与发布

`--qa` 在临时目录运行 `/S /LOCAL /D=...`。该模式跳过系统注册。另编译旧版、错误版本和替换失败的测试安装器，确认失败后恢复原文件。`smoke_registration.py` 编译专用测试副本，将开始菜单重定向到临时目录，使用随机命名的临时 HKCU 测试项。退出时清理这些测试项。两种测试均不操作真实的自启和卸载项。

发布包共六项。仅上传 `AgentMochi-vX.Y.Z-windows-x64.zip`、`AgentMochi-vX.Y.Z-windows-x64-setup.exe`、`AgentMochi-vX.Y.Z-winget.zip`、`update.json`、`update.sig`、`SHA256SUMS`。对照 Git 标签、清单和远端资产 SHA-256。WinGet 清单仅在本机用 `winget validate` 验证。开发预发布必须标记为 Pre-release。保留干净系统、跨屏 DPI 和真实账号的独立验收要求。
