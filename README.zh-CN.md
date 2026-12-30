<p align="center">
  <img src="docs/assets/readme/agentmochi.svg" width="72" height="72" alt="AgentMochi" />
</p>

<h1 align="center">AgentMochi</h1>

<p align="center"><strong>Windows 任务栏里的 AI 用量球</strong></p>

<p align="center">还剩多少额度，什么时候重置？把鼠标放到用量球上就能看到。额度快用完时，精灵会在桌面一角提醒你。</p>

<p align="center"><a href="README.md">English</a> | 简体中文</p>

<p align="center">
  <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.1.3/AgentMochi-v0.1.3-windows-x64-setup.exe"><strong>Windows x64 安装版</strong></a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.1.3/AgentMochi-v0.1.3-windows-x64.zip">便携 ZIP</a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/tag/v0.1.3">v0.1.3 正式版</a>
  · <a href="docs/getting-started.zh-CN.md">使用指南</a>
</p>

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-reduced-motion: no-preference)" srcset="docs/assets/readme/workflow-mobile-zh.webp" />
    <source media="(max-width: 600px)" srcset="docs/assets/readme/dashboard-zh.webp" />
    <source media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/readme/workflow-zh.webp" />
    <img src="docs/assets/readme/overview-zh.webp" width="920" alt="带橙色 Claude 图标的任务栏用量球，上半环从 72% 缩到 15%，下半环保持 49%。Claude 精灵在右下角打了个哈欠，随后单击用量球打开仪表盘，查看用量趋势。" />
  </picture>
</p>

<p align="center">
  <sub>演示使用模拟数据。Claude Code 的 5 小时额度从 72% 降到 15%，7 天额度还剩 49%。 <a href="docs/assets/readme/overview-zh.webp">查看静态图</a></sub>
</p>

## 用量球怎么看？

- **任务栏**　中心图标代表当前服务，外环越短，剩余额度越少。以 Claude Code 为例，上半环看 5 小时额度，下半环看 7 天额度。
- **多家用量**　在[设置 → 任务栏](docs/releases/taskbar-v0.1.1.png)勾选常用厂商。可以把 Codex 额度和 DeepSeek 余额并排放在任务栏，也可以每 10 秒轮换一家。
- **精灵提醒**　额度不足时，精灵会打个哈欠，5 秒后自动消失。在「设置 → 提醒」可选择屏幕，拖动调整精灵和文字提醒的位置。
- **仪表盘**　单击用量球，比较不同账号的剩余额度和近期消耗速度。打开「重置时间线」，看看哪个账号先恢复额度。

## 下载与安装

适用于 Windows x64，本版在 Windows 11 上验证。下载[安装版](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.3/AgentMochi-v0.1.3-windows-x64-setup.exe)，安装后从开始菜单打开。也可以下载[便携版](https://github.com/chukui2005/AgentMochi/releases/download/v0.1.3/AgentMochi-v0.1.3-windows-x64.zip)，解压后双击 `agentmochi.exe`。

已有旧版？在「设置 → 更新」下载正式版。安装版 v0.1.2 及更早版本请先退出托盘程序，再运行新安装包。便携版请退出旧程序，将 ZIP 解压到新目录。[升级与回退](docs/releases/distribution.md)

安装文件没有 Windows 发布者证书，可能提示「未知发布者」。可按[校验步骤](docs/getting-started.zh-CN.md#校验下载文件)核对下载文件。

## 连接账号

在「设置 → 添加账号」选择服务，给账号起个名字。保存 Codex 或 DeepSeek 后会自动选中新账号。核对来源后，可以只查一次，也可以开启后台监控。

| 服务 | 能看到什么 | 如何连接 |
| --- | --- | --- |
| Claude Code | 5 小时和 7 天额度、重置时间 | 配置 `statusLine` 桥接，读取 Claude Code 提供的额度 |
| OpenAI Codex | 各周期剩余额度、可用积分 | 在 Codex 里用 ChatGPT 登录。默认连接本机程序，文件登录也可选 [OAuth](docs/getting-started.zh-CN.md#codex-oauth) |
| GitHub Copilot | 套餐剩余量、重置日期 | 选择已登录且兼容的 `copilot-runtime.exe` |
| DeepSeek | 各币种余额、API 可用状态 | 填写 API Key，选择「授权查询一次」或「授权并开启」 |
| Kimi（月之暗面） | API 余额 | 添加账号时填写 API Key |
| 智谱 GLM | 中国站个人版 Coding Plan 用量 | 添加账号时填写 API Key |
| OpenRouter | 单个密钥的限额 | 添加账号时填写 API Key |

Codex 本机程序和 DeepSeek 已用真实账号核对。Codex OAuth 和表中其他服务只做过离线验证，具体读数可能因套餐而异。Cursor 与硅基流动中国站目前只能在本机整理账号。[查看各服务的接入限制](docs/getting-started.zh-CN.md#连接服务)

### 让 Codex 或 Copilot 自动刷新

**Codex OAuth** 可在 Codex 关闭时查询额度。它会读取 Codex 已保存在本机 `auth.json` 中的登录信息。使用系统凭据库时，请保留「本机程序」。

核对连接方式和当前登录账号，点击「开启后台监控」并确认。首次查询成功后，默认每 3 分钟刷新一次。已开启的账号可以点「立即刷新」。只想试一下时，选择「手动查询」即可。

每个服务可监控一个登录账号。切换连接方式、账号或工作区前，请先关闭监控。若升级后监控暂停，请[核对来源和当前登录](docs/getting-started.zh-CN.md#常见问题)，再重新授权。

[查看各服务的连接步骤和中转站设置](docs/getting-started.zh-CN.md#连接服务)

## 让精灵提醒你

在「设置 → 精灵」里从八套皮肤中挑一套，安装后点「预览」。无需添加账号就能看打哈欠、失力和惊讶三个动作。

想收到自动提醒，请开启对应账号的后台监控，打开「预警时显示精灵」并保存。**Claude Code、Codex、DeepSeek 和 Kimi** 支持精灵预警，其中 Codex 对应 ChatGPT 精灵。其余四套皮肤可手动预览。

## 共享屏幕

用量历史保存在本机。共享屏幕前，右键任务栏上的用量图标并开启「[隐私模式](docs/getting-started.zh-CN.md#共享屏幕与本地隐私)」，可以隐藏仪表盘和新提醒中的账号名和金额。

[使用指南](docs/getting-started.zh-CN.md) · [反馈问题](https://github.com/chukui2005/AgentMochi/issues) · [参与贡献](CONTRIBUTING.md) · [Apache-2.0 许可证](LICENSE) · [第三方声明](docs/licenses.md)
