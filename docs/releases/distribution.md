# Windows x64 分发与验证 / Distribution and verification

[下载最新正式版](https://github.com/chukui2005/AgentMochi/releases/latest) · [精灵皮肤中心](v0.0.21.md) · [更新界面](v0.0.20.md) · [服务核验](../providers.md) · [维护者打包步骤](../../packaging/README.md)

## 选择安装方式

| 项目 | 当前用户安装 | 便携文件夹 |
| --- | --- | --- |
| 启动 | 安装后从开始菜单打开 AgentMochi | 解压 ZIP 后双击 `agentmochi.exe` |
| 默认位置 | `%LOCALAPPDATA%\Programs\AgentMochi` | 自选独立目录 |
| 升级 | 看到红点后点「重启并更新」。旧版操作见下文 | 退出旧版，解压到新的目录 |
| 回退 | 从一个已安装版本升级后，开始菜单提供一次「还原上一版」 | 保留旧目录，退出新版后打开旧版 |
| 移除 | Windows「已安装的应用」卸载，保留本地数据 | 先关闭该副本的登录自启，再删除程序文件 |

v0.0.20 首次提供安装器。v0.0.16–19 的 ZIP 没有安装回退记录。两个版本均按当前用户读取 `%APPDATA%\AgentMochi`，不把账号放进安装目录。回退仅替换应用程序。更换路径前先关闭旧路径的登录自启，再到新版「设置 → 通用」开启。程序不会接管其他路径的同名启动项。请单独备份自选皮肤、历史和配置。

如果要回退到 v0.1.2 或更早版本，请先在「设置 → 连接与授权」关闭 Codex OAuth 监控，回退后重新确认本机程序连接。v0.1.3 起支持 Codex OAuth。

## 验证更新

1. 自 v0.1.5 起，登记的安装版默认开启「自动下载更新」。旧版保存的开关保持原值。托盘每 15 分钟查看一次本机设置，自动检查间隔至少 24 小时。关闭开关后可手动检查和下载，已经开始的下载可能会完成。便携版可选自动检查，始终手动下载。
2. 正式版验证 `stable.json` 原始字节的 Ed25519 签名、版本、通道和平台。签名在 `stable.sig`，信任的公钥随程序编译。更新记录保存在 `%APPDATA%\AgentMochi\updates.json`。检查失败时，旁边的 `updates-error.json` 只记录错误类型和时间，方便重开设置后查看，不含账号、凭据和响应内容。
3. 通过验证的新版安装包先写入临时文件，校验长度和 SHA-256 后才保留到 `%LOCALAPPDATA%\AgentMochi\updates`。仪表盘设置齿轮和设置侧栏出现红点表示可重启更新。重开程序后可离线复核已有安装包。安装包受损时，手动点「下载更新」，原文件移到独立的 `invalid-` 子目录后重新下载。
4. 点击「重启并更新」后，程序复核新版签名、安装包和安装位置，待安装器就绪后退出。升级成功后会重新启动托盘。设置未保存或精灵还在传输时请先完成这些操作。普通退出不会安装。v0.1.3 和 v0.1.4 需手动下载后点「立即安装并重启」，再确认安装。
5. 手动升级时，选择「打开目录」，或在文件资源管理器打开 `%LOCALAPPDATA%\AgentMochi\updates`。先退出托盘程序。安装版请运行安装包，便携版请将 ZIP 解压到新目录并保留旧目录。

**检查更新时遇到限流**　同一出口 IP 上的程序共用 GitHub 匿名 API [请求限额](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)。v0.1.2 可能显示「无法连接 GitHub」，v0.1.3 会区分限流、拒绝访问和网络故障。可等到提示的本地时间再试，或直接从[正式发布页](https://github.com/chukui2005/AgentMochi/releases/latest)手动下载。无需向应用提供 GitHub 令牌。

**v0.1.4 起支持备用入口**　如果查询最新版时确认遇到限流，应用会自动从官方 Releases 定位同一版本的 `stable.json` 和 `stable.sig`。验签成功后沿用你的更新设置。已知等待时间时，再次点击「检查更新」会直接重试备用入口，到期后恢复主通道。若备用连接失败，可手动重试。若下载服务也限流且给出重试时间，按钮会等到下载服务允许重试时恢复。检查失败会保留上次验证记录。

若安装器未就绪，应用会继续运行。若已退出但升级失败，请关闭占用文件的其他实例，重新打开 AgentMochi 后重试。安装器在替换前后核验版本，替换失败尝试恢复原程序。若提示更新已安装但未能启动，请从开始菜单打开 AgentMochi。

也可用已有的可信版本在 PowerShell 中单独操作。第三行只读取本地目录，正式版需要 `stable.json`、`stable.sig` 及对应的两个安装文件。旧 Beta 使用同一发布页的 `update.json` 和 `update.sig`。第二行中的版本要与第一行返回的版本一致。

```powershell
.\agentmochi.exe update check
.\agentmochi.exe update download 0.1.4 portable
.\agentmochi.exe update verify .\release-files
```

首次从发布页下载请核对仓库、版本和 [SHA256SUMS](https://github.com/chukui2005/AgentMochi/releases/latest/download/SHA256SUMS)。同一下载页面提供的摘要用于核对完整性。对来自网络的包使用另一个已信任的程序或公钥验证签名。Ed25519 签名覆盖两个包的摘要，不覆盖 WinGet ZIP。当前主程序与 NSIS 文件均无 Authenticode 证书。

## 精灵动画与发布验证

从「设置 → 精灵」单独安装[八套动画](../skins.md)。更新客户端不会自动下载动画。正式版的 `SHA256SUMS` 列出七个文件的摘要。八个动画包仍从 v0.0.21 获取。正式版和旧 Beta 各有一份签名清单，均只覆盖相同的安装器和便携 ZIP。客户端通过随程序发布的固定目录验证每个动画包的大小和 SHA-256。

[v0.1.4 更新说明](v0.1.4.md) · [安装、回退和公开附件验收](../reviews/v0.1.4.md) · [限流与取消检查](../reviews/update-fallback.md)

[v0.1.3 更新说明](v0.1.3.md) · [安装、回退和公开附件验收](../reviews/v0.1.3.md) · [Codex OAuth](../reviews/codex-oauth.md)

[v0.1.2 更新说明](v0.1.2.md) · [任务栏悬停验收](../../openspec/changes/isolate-taskbar-popup-measurement/verification.md) · [仪表盘切页验收](../../openspec/changes/stabilize-dashboard-switching/verification.md)

[v0.1.1 更新说明](v0.1.1.md) · [多厂商任务栏验收](../reviews/taskbar-provider-layouts.md) · [精灵预警去重](../../openspec/changes/prefer-sprite-alerts/verification.md)

[v0.1.0 正式版验收记录](../reviews/v0.1.0.md)覆盖两版实际安装包往返、配置、五类 JSON 输出及两种客户端验签。

[v0.0.24 Beta 验收记录](../reviews/v0.0.24.md)覆盖接入流程、多币种提醒、更新签名和下载校验。

[v0.0.23 Beta 验收记录](../reviews/v0.0.23.md)覆盖 Codex 与 Copilot 自动监控、更新签名和旧版兼容性。

[v0.0.22 验收记录](../reviews/v0.0.22.md)覆盖内置图标、更新签名和旧版配置兼容性。

[v0.0.21 验收记录](../reviews/v0.0.21.md)包含 Windows CI、离线验签、成品解码和 14 个公开附件的元数据核对。该轮未做实机安装、升级回滚、真实账号预警或从公网下载成品。

## 验证记录

下表的安装与回退操作来自 v0.0.20。WinGet 链接指向本次发布的本地清单。

| 项目 | 当前证据 | 尚待验证 |
| --- | --- | --- |
| 配置 | 用 v0.0.16–19 各建两个虚构账号和 73 秒间隔。v0.0.20 只读打开时配置摘要不变，修改为 90 秒后旧版能重新读取。检查 `status --json` 顶层键 | 非空用户历史和真实服务，v0.1.0 的契约测试另见上方记录 |
| 安装与回退 | 在当前 Windows 主机用隔离目录实跑。用旧版程序组装测试安装器，验证首次安装、同版修复、拒绝降级、锁定、强制失败恢复、一次回退和卸载。测试副本将菜单与注册表指向临时位置，确认同名外部启动项保留 | 干净 Windows 10/11 系统中的真实菜单、图形界面与卸载 |
| 发布校验 | Rust 和 Python 分别验签。对两个包、清单和签名各翻转一位，四次均拒绝。单元测试覆盖中途取消、截断、越界及旧清单 | 其他机器上的实际升级 |
| WinGet | 中英文清单经 `winget validate` 检查，逐项比对 URL 和安装器 SHA-256。[发行附件中的 `…-winget.zip`](https://github.com/chukui2005/AgentMochi/releases/latest) | 未提交到公共源，不能按公共包名安装 |
| Windows 构建 | [v0.0.16](https://github.com/chukui2005/AgentMochi/actions/runs/52110359951) 暴露文件占用问题，[v0.0.17](https://github.com/chukui2005/AgentMochi/actions/runs/52112124189) 暴露高缩放图标断言问题。修复后 [v0.0.18](https://github.com/chukui2005/AgentMochi/actions/runs/52113933052) 与 [v0.0.19](https://github.com/chukui2005/AgentMochi/actions/runs/52115132289) 全流程通过 | 单屏环境未验证跨屏 DPI |

## English

Use the installer for a Start menu entry or extract the portable ZIP to a folder of your choice. Both editions use the same Windows user profile. Turn off login startup in the old copy before changing paths. Uninstalling keeps your data.

Open **Settings → Updates** to check for a new version. Daily checks are optional. GitHub limits anonymous API requests by public IP address. In v0.1.2 this can appear as “Could not reach GitHub.” In v0.1.3, wait until the retry time shown or download from the [release page](https://github.com/chukui2005/AgentMochi/releases/latest). No GitHub sign-in is required.

**Rate limits in v0.1.4 and later** — When GitHub limits the latest release API, AgentMochi gets the manifest and signature from the same version on GitHub Releases. Until the API retry time, **Check for updates** retries this route directly. If the download service also reports a retry time, the button is available again at that time. A failed check keeps the last verified release. The same update preferences apply to both sources.

- **Installed v0.1.5 or later** checks daily and downloads in the background by default. Previous preferences are preserved. A red dot means the installer is verified. Click **Restart and update** to install. You can close the app and return later. Turn off **Download updates automatically** to check and download manually.
- **Installed v0.1.3 and v0.1.4** offer **Install and restart** after downloading the new installer. Save your settings and confirm when ready.
- **Manual upgrade** — Quit the tray app before running an installer from the release page. This is also how to upgrade from v0.1.2 or earlier.
- **Portable ZIP** users should quit the old copy, extract the new ZIP to a separate folder and keep the old folder for rollback.

For an installed upgrade, use **Restore previous version** in Start to roll back once. Before returning to a version without [Codex OAuth](../getting-started.md#codex-oauth), stop OAuth monitoring. You can reconnect through the local Codex app on the older version.

### Download verification

Stable clients check GitHub Latest and verify `stable.json` with `stable.sig` against the built-in Ed25519 public key. Older Beta clients use `update.json` and `update.sig` for the same packages. AgentMochi checks the file size and SHA-256 before saving the file to `%LOCALAPPDATA%\AgentMochi\updates`. The installer and application have no Windows Authenticode certificate.

The three CLI examples above check for updates, download a verified ZIP and verify both packages offline with a trusted client. Use `installer` in the download command for Setup. WinGet manifests have been validated locally and are not in the public catalog. Download optional animations in [Settings → Sprites](../getting-started.md#try-a-sprite).

The [v0.1.4 checks](../reviews/v0.1.4.md) used isolated directories on Windows 11. Live quota comparisons cover the local Codex app and DeepSeek. Codex OAuth was tested with simulated responses. This release was not tested on a clean Windows installation or with mixed display scaling.
