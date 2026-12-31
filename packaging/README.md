# AgentMochi Windows 打包

[用户安装与回退](../docs/releases/distribution.md) · [NSIS 编译参数](https://nsis.sourceforge.io/Docs/Chapter3.html) · [WinGet 清单](https://learn.microsoft.com/windows/package-manager/package/manifest) · [清单验证](https://learn.microsoft.com/windows/package-manager/winget/validate)

## 构建

使用可信的 Windows x64 源码目录、Rust MSVC 和 Windows SDK。打包额外需要 Python 3.11+、[NSIS](https://nsis.sourceforge.io/Download) 与 WinGet，仅用于制作和验证发布文件。v0.0.20 测试环境使用 Python 3.13.3、cryptography 46.0.3、PyYAML 6.0.3、NSIS 3.13 和 WinGet 1.30.320。请先准备好同版本的 `docs/releases/vX.Y.Z.md`，指定本机真实的编译器路径和一份可信的上一版程序。

```powershell
python -m pip install -r packaging/requirements.txt
python -B scripts/check.py --all --staged-docs
if ($LASTEXITCODE) { throw 'Preflight checks failed' }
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

[Windows 工作流](../.github/workflows/windows.yml) 处理 PR、主分支推送和手动运行。每次并行跑 `check` 和 `package`，两项必须通过。只有 main 的推送或手动运行才保留七天候选包。普通合并不会发版。用例和覆盖率见[测试说明](../docs/testing.md)。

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

### 推送版本标签后自动发布正式版

维护者在 Windows 上使用已有的 DPAPI 签名环境、Python 3.11+、Git、WinGet 和已登录的 [GitHub CLI](https://cli.github.com/)。在本机使用浏览器登录 `gh auth login` 即可，确认有权读取本仓库的 Actions 产物，并使用现有 Git 身份推送标签。工作流使用短期 `GITHUB_TOKEN`，无需新增个人访问令牌或上传私钥。限制版本标签的推送权限，仅允许可信发布者操作。

1. 发布经确认后，在一个 PR 中准备改动、Cargo 版本和锁文件、CHANGELOG 与 `docs/releases/vX.Y.Z.md`。发行说明会进入便携包和 GitHub Release。合并后在 [Windows](https://github.com/chukui2005/AgentMochi/actions/workflows/windows.yml) 选择对应 main 提交的成功运行，记下 URL 中的运行编号。PR 的编号或运行不能替代它。
2. 完成该版本的升级、回退等实机验收。在干净的可信工作树中检出该次 main 提交，确认下列完整 SHA 与已审查提交一致。将 `$runId` 设为上述运行编号，`$trusted` 设为此前验证过的正式版 `agentmochi.exe` 的绝对路径。请勿使用刚下载的未签名程序。

~~~powershell
$commit = git rev-parse HEAD
python -B packaging/tag_release.py prepare --commit $commit --run $runId --trusted $trusted
if ($LASTEXITCODE) { throw '未生成可发布的标签' }
~~~

脚本检查本地检出、远端 main、已公开正式版的最高版本和 Windows 两项作业，下载指定尝试唯一的四项候选，核对 GitHub 摘要和原生 WinGet 清单。在临时目录签署 stable 与 development，调用可信客户端离线验签，并验证包、清单或签名被修改及未验证下载均被拒绝。本地附注标签只带候选来源和公开签名，更新私钥留在本机。命令不会推送或创建草稿。

3. **以下推送会公开正式版。** 获准发布后，将 `$tag` 设为前一步输出的精确版本（含 v）。再次核对标签和提交，只推送这一条。

~~~powershell
git show --no-patch $tag
git push origin "refs/tags/$tag"
~~~

[发布工作流](../.github/workflows/publish-release.yml) 从 main 读取脚本，只读作业核对新标签事件、来源签名、候选摘要与双通道签名。发布作业使用同一份已核验的源码，复核标签对象及候选，先创建草稿并上传。核对远端标题、说明、八项附件的名称、状态、字节数与 SHA-256，再次读取草稿后复查正式版最高版本、main 及标签，才会公开并复核 Latest。两阶段均不执行下载的二进制文件。推送完成后检查[最新正式版](https://github.com/chukui2005/AgentMochi/releases/latest)、固定附件链接和应用内更新。安装包和 ZIP 使用带版本的文件名，首页统一链接到最新正式版的 Assets。

### 失败处置

- 候选缺失、已过期或只重跑失败作业时，在 main [手动运行完整 Windows 工作流](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)，重新核对提交与签署条件。不要临时编译另一份安装器替代。主分支向前移动时重新审查。
- 同版本、已存在的草稿、轻量或移动的标签、元数据不符均会停止。中断时先检查 Release 和草稿。只读请求可有限重试，创建、上传和公开失败不会自动重试。不要强推、删除标签或覆盖附件。仅在确认无写入且候选仍有效时重跑失败的发布作业。
- 若草稿已经创建，先由维护者独立核查远端状态、失败原因和所有文件。若已公开但复查失败，先核查 Latest 和签名，必要时用更高版本修正。历史 Beta 和手动恢复工具 `beta.py` 仍需独立授权，禁止与自动工作流同时操作同一版本。
