# AgentMochi Windows 打包

[用户安装与回退](../docs/releases/distribution.md) · [NSIS 编译参数](https://nsis.sourceforge.io/Docs/Chapter3.html) · [WinGet 清单](https://learn.microsoft.com/windows/package-manager/package/manifest) · [清单验证](https://learn.microsoft.com/windows/package-manager/winget/validate)

## 构建

使用可信的 Windows x64 源码目录、Rust MSVC 和 Windows SDK。打包额外需要 Python 3.11+、[NSIS](https://nsis.sourceforge.io/Download) 与 WinGet，仅用于制作和验证发布文件。v0.0.20 测试环境使用 Python 3.13.3、cryptography 46.0.3、PyYAML 6.0.3、NSIS 3.13 和 WinGet 1.30.320。请先准备好同版本的 `docs/releases/vX.Y.Z.md`，指定本机真实的编译器路径和一份可信的上一版程序。

```powershell
python -m pip install -r packaging/requirements.txt
cargo fmt --all -- --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
python -B -m unittest discover -s packaging -p 'test_*.py'
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
pwsh -NoProfile -File packaging/Build-WindowsRelease.ps1 -TargetDir $target
if ($LASTEXITCODE) { throw 'Windows release build failed' }
$release = Join-Path $target 'x86_64-pc-windows-msvc/release'
$icon = Join-Path $release 'mochi.ico'
$nsis = (Get-Command makensis.exe).Source
$binary = Join-Path $release 'agentmochi.exe'
$previous = 'target/qa/v0.0.31/agentmochi.exe'
$folder = 'target/releases/v0.1.0'
python -B packaging/build_release.py --folder $folder --binary $binary --makensis $nsis --icon $icon --qa --baseline $previous
```

示例中先将可信 v0.0.31 便携 ZIP 解压到 `target/qa/v0.0.31`。发行目录使用空目录。普通 `cargo build --release` 仍可用于开发。发行脚本读取 [Cargo 构建消息](https://doc.rust-lang.org/cargo/reference/external-tools.html#build-script-output)的 `out_dir`，复制本次 CLI 生成的图标到发行二进制旁，并核对 [Windows 版本资源](https://learn.microsoft.com/windows/win32/menurc/versioninfo-resource)中的预发布标记。发行构建脚本对 `x86_64-pc-windows-msvc` 显式启用 `+crt-static`，构建之后与打包之前均检查架构、应用清单、直接和延迟导入。检查只针对 Rust 主程序。`check_windows_compat.py` 仅用 Python 标准库，遇到未识别的 DLL 应先核实来源。预检不能证明所有系统 API 或运行时加载均可用。

查询 Microsoft Store 安装信息用到 Windows 自带的 `combase.dll`。在 Windows 11 x64 上核对了客户端的导入表和 `windows-core` 的绑定，直接导入的是 [CoIncrementMTAUsage](https://learn.microsoft.com/windows/win32/api/combaseapi/nf-combaseapi-coincrementmtausage)。安装包不附带该 DLL。

v0.0.22 起，公开包采用默认图标。打包前检查九张图标及 `--icon-license` 输出，拒绝 text-marks 纯文字版。不要把用户配置、密钥、授权记录、自定义皮肤或未核准资产放进发布目录。

## 隔离验收

`--qa` 编译故障副本以验证错误恢复。以下命令另用本地留存的可信历史发行包验证实际版本往返。仅提供本机拥有的历史版本路径即可。不要并发执行安装验收，所有安装器共享同一个互斥锁。

```powershell
python -B packaging/smoke_upgrades.py $folder target/releases/v0.0.31 target/releases/v0.0.24 target/releases/v0.0.20
python -B packaging/smoke_registration.py --work $target --makensis $nsis --icon $icon --baseline $previous --binary $binary
# 使用支持独立设置窗口的旧版程序。资源文件需要与当前构建的版本一致。
$resource = Get-ChildItem "$release/build/agentmochi-cli-*/out/agentmochi.res" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
python -B packaging/smoke_handoff.py --work $target --compiler $nsis --icon $icon --baseline $previous --resource $resource.FullName
pwsh -NoProfile -File packaging/Test-CleanWindows.ps1 -Releases target/releases
```

前两项会运行指定的可信程序，使用临时配置。末项默认只做本地校验，详见 [Windows 11 干净来宾验收](clean-windows.md)。无签名的本地候选包只有安装器、便携 ZIP、WinGet ZIP 和 SHA256SUMS。对照摘要可检查文件完整性，不能替代来源验证。

## 可选动画成品

v0.0.21 的发布者在打包命令中增加 `--sign --sprite-packs <已批准成品目录>`。使用可信的源码和空的输出目录。该目录应含 `claude_code.pack`、`codex.pack`、`deepseek.pack`、`kimi.pack`、`grok.pack`、`gemini.pack`、`doubao.pack`、`qwen.pack`。每套独立上传。完整成品不写入应用包、更新清单或 Git。

`cargo run --offline --locked -p agentmochi-cli --example sprite-catalog -- <成品目录>` 在临时目录按客户端下发流程逐套核验。首次离线使用前先准备好依赖。附加第二个输出目录参数可重建 72 × 72 像素的小头像。打包与 `check_artifacts.py` 复用该程序检查八个动画包的固定长度、SHA-256、解码和帧数。只在发布动画包时需要完整的八套成品。v0.0.22 至 v0.0.24 沿用 v0.0.21 的固定动画目录，只发布六项客户端附件。仅从源码编译或运行工作区测试无需下载它们。

## 身份与校验

- 普通贡献者无需私钥。上面的命令默认不签名，也不会上传任何文件。使用空的输出目录，避免混入旧文件。每次重新编译 NSIS 后必须重新计算摘要和签名。
- 发布者仅在持有项目原密钥的可信账户下给上述打包命令增加 `--sign`。`packaging/update-key.pub` 是客户端固定的公钥。私钥由当前用户的 [Windows DPAPI](https://learn.microsoft.com/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) 加密，保存在仓库外的 `%LOCALAPPDATA%\AgentMochiRelease\ed25519-user.dpapi`。禁止提交、发布或共享该文件。按账户恢复策略保护签名环境，单独复制密文不足以保证换机恢复。签名操作只在可信本机执行，不能对未审查的构建使用生产密钥。
- `init-key` 仅用于新项目首次创建根密钥。当前项目已有信任根，禁止覆盖。变更密钥需要先设计受信任的迁移流程。旧客户端无法直接信任任意新公钥。
- 构建端用 [cryptography Ed25519](https://cryptography.io/en/latest/hazmat/primitives/asymmetric/ed25519/) 对清单的原始字节签名。客户端用 [ring Ed25519](https://docs.rs/ring/latest/ring/signature/static.ED25519.html) 验证。清单包含两个包的固定通道、平台、版本、长度与 SHA-256。下载地址由客户端按仓库、版本和文件名构造。

签名后在可信目录执行以下命令。`check_artifacts.py` 验证下载文件时只运行 `--trusted` 和 `--previous` 指定的已知程序，不运行待验证目录里的安装器。可重复传入多个 `--previous`。

```powershell
python -B packaging/check_artifacts.py --folder $folder --trusted $binary --previous $previous
python -B packaging/check_upgrade.py --trusted $binary --previous $previous --previous target/qa/v0.0.24/agentmochi.exe --beta target/releases/v0.0.24
```

## 范围与发布

`--qa` 在临时目录运行 `/S /LOCAL /D=...`。该模式跳过系统注册。另编译旧版、错误版本和替换失败的测试安装器，确认失败后恢复原文件。`smoke_registration.py` 编译专用测试副本，将开始菜单重定向到临时目录，使用随机命名的临时 HKCU 测试项。退出时清理这些测试项。两种测试均不操作真实的自启和卸载项。

`smoke_handoff.py` 沿用相同的注册表和菜单隔离方式。测试使用旧版设置子进程及记录启动次数的测试程序，覆盖错误调用方、缺失就绪事件、等待退出、交换失败、升级成功和回退。安装器仅在应用内确认的交接流程中启动新托盘，单独运行安装器或使用普通静默安装参数不会重启应用。测试文件仅用于本地验证。

历史 Beta 发行文件共六项，包括 `AgentMochi-vX.Y.Z-windows-x64.zip`、`AgentMochi-vX.Y.Z-windows-x64-setup.exe`、`AgentMochi-vX.Y.Z-winget.zip`、`update.json`、`update.sig`、`SHA256SUMS`。v0.0.21 另有上述八个 `.pack`，共 14 个附件。校验清单覆盖另 13 项。对照 Git 标签、清单和远端资产 SHA-256。WinGet 清单仅在本机用 `winget validate` 验证。开发预发布必须标记为 Pre-release。保留干净系统、跨屏 DPI 和真实账号的独立验收要求。

v0.1.0 起正式版共八项。新增 `stable.json` 和 `stable.sig`，签名清单通道为 stable。保留 `update.json` 和 `update.sig` 供旧 Beta 读取，通道为 development。两份清单必须对应相同的版本及安装文件。历史 Beta 不会被推荐。签名目录须有七条 SHA256SUMS 记录。

正式版默认使用固定仓库的 [Latest 接口](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)。支持备用检查的构建在 API 限流时还会读取[最新附件的固定链接](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases#linking-to-the-latest-release)。发布后确认 `releases/latest/download/stable.json` 首跳指向本仓库 `releases/download/vX.Y.Z/stable.json`。保留附件名称、同标签签名和现有校验步骤。

## 持续集成与正式版交付

[Windows 工作流](../.github/workflows/windows.yml) 在推送、拉取请求和手动运行时并行进行测试和独立的 Windows 打包验证，两项都需通过。只在主分支手动运行时保存短期候选包，保留七天。公开下载页仍指向最近一次已发布版本。远端验证需先将工作流合入默认分支，参见 [GitHub 手动运行说明](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)。

### 离线检查

先完成上文的静态构建，确保 `$binary` 指向本机可信主程序，`$nsis` 指向可信 NSIS 编译器。第一行使用全新的临时目录复现 CI。托管环境只核验 WinGet 清单内容，原生 `winget validate` 仍由正式打包与签名预检执行。

~~~powershell
$ciFolder = Join-Path $env:TEMP ("mochi-ci-" + [guid]::NewGuid())
pwsh -NoProfile -File packaging/Test-Candidate.ps1 -TargetDir $target -OutputDir $ciFolder -MakeNsis $nsis
python -B packaging/beta.py --candidate --folder $ciFolder --trusted $binary
python -B scripts/check-doc-links.py --staged
openspec validate --all --strict
~~~

链接检查的 `--staged` 只读 Git 暂存内容。省略该参数时检查工作区，允许本地草稿链接到本机验收材料。便携包内的说明和许可文件统一使用 LF 换行，确保不同检出环境的文本字节一致。

候选包只有安装器、便携 ZIP、WinGet ZIP 和 SHA256SUMS。任何额外文件、错误摘要、版本、内嵌主程序、说明或清单差异都会导致失败。候选结果用于评审，无权写入 Releases。CI 不访问本机签名材料。

### 创建草稿与发布

以下操作仅供获得相应授权的维护者使用。先确认可信提交的 CI、Windows 本机测试和版本说明通过。在干净的源码检出中，从已审查的静态构建开始，在独立空目录按上文使用 `--sign` 生成八个附件。将 `$signed` 设为该目录，先离线检查。本流程不含精灵附件，也不接受混入的旧文件。

~~~powershell
python -B packaging/beta.py --folder $signed --trusted $binary
~~~

远端操作需要已登录的 GitHub CLI，仓库固定为 chukui2005/AgentMochi。版本号取自 Cargo.toml。另行授权创建并推送同版本的 Git 标签后，核对已批准的完整提交 SHA。工具不会自行创建标签。获得草稿授权后，只执行下列命令。

~~~powershell
$commit = git rev-parse HEAD
python -B packaging/beta.py --folder $signed --trusted $binary --stable --create-draft --commit $commit
~~~

核对草稿 ID、标题、版本说明、八个附件和 GitHub 返回的摘要。取得本次公开发布授权后，把该正整数 ID 填入 `$draftId`，从相同可信检出执行下列命令。

~~~powershell
python -B packaging/beta.py --folder $signed --trusted $binary --stable --publish-draft $draftId --commit $commit
~~~

仅对指定草稿提交一次发布请求，正式版明确传入 `prerelease=false` 和 `make_latest=true`，发布后复查 Latest。工具保留历史文件名 beta.py，正式版远端操作未指定 `--stable` 时拒绝执行。请求超时、验证错误或部分上传后先检查远端实际状态。工具不会自动重试、覆盖或删除资产。若远端已公开而后置核验失败，应立即核查公开页面。在确认可公开下载后，按授权范围更新中英文入口。参见 [GitHub CLI 创建草稿](https://cli.github.com/manual/gh_release_create) 和 [Releases 接口](https://docs.github.com/en/rest/releases/releases)。
