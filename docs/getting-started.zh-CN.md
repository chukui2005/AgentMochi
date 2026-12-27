# AgentMochi 使用指南

[项目首页](../README.zh-CN.md) · [English](getting-started.md) · [文档目录](README.md) · [下载 v0.0.20](https://github.com/chukui2005/AgentMochi/releases/tag/v0.0.20)

适用于 Windows 10 和 11 x64。当前是**开发预发布**。计划购买、充值或执行大任务前，请以服务商账号页的实际读数为准。

## 安装与启动

| 选择 | 怎么打开 | 注意事项 |
| --- | --- | --- |
| [安装版](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.20/AgentMochi-v0.0.20-windows-x64-setup.exe) | 为当前 Windows 用户安装，从开始菜单打开 AgentMochi | 提供卸载入口 |
| [便携版 ZIP](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.20/AgentMochi-v0.0.20-windows-x64.zip) | 解压到独立目录，双击 `agentmochi.exe` | 如果设置了登录自启，请保持目录位置不变 |

两种版本共用当前 Windows 用户的本机数据。切换版本前，右键旧版图标并选择「退出」。再次双击程序会唤回面板，关闭面板后托盘仍在运行。

如需切换语言，打开「设置 → 通用 → 界面语言」，选择简体中文或 English 后保存。

## 连接服务

点击「添加账号」，选择服务，填写本地名称并保存。此时只建立了本地记录。接下来打开**设置 → 连接与授权**，选中刚添加的账号。

<p align="center">
  <img src="releases/connections.png" width="720" alt="虚构的 DeepSeek 账号连接页。授权测试和授权开启后台监控分别操作。" />
</p>

| 服务 | 第一次查询 |
| --- | --- |
| **DeepSeek、Kimi、智谱 GLM、OpenRouter** | 添加账号时填写 API Key。在连接页核对请求地址，再点击「授权并测试」。Kimi 查询月之暗面 API 余额，GLM 查询中国站个人版 Coding Plan 用量。OpenRouter 默认查询单个 Key 的限额，有权限时可[单独查询账号点数](balance.md)。 |
| **Claude Code** | 点击「复制桥接配置」，合并到 Claude Code 的 `settings.json`。已有 `statusLine` 时，请用[包装脚本](quota.md)保留原状态栏。桥接本身没有文字输出。等 Claude Code 传入额度样本后，点击「授权并测试」读取。 |
| **OpenAI Codex** | 先在 Codex 登录。核对 `codex.exe` 完整路径，也可以点「浏览…」选择。点击「授权并测试」，确认当前登录与本地账号对应，再点「确认并查询一次」。额度临时保存在内存中，过期或退出后清除。 |
| **GitHub Copilot** | 需要另行安装并登录兼容的 `copilot-runtime.exe`。核对程序路径和登录身份后，确认单次查询。SDK 查询成功后会保存本地用量快照。 |
| **Cursor、硅基流动中国站** | 可在本机整理账号，暂时没有可用的实时额度来源。 |

**使用中转站**时，打开「设置 → 中转站 → 添加站点」，填写 HTTPS 地址和该站专用密钥。核对目标并预览单位，再保存。支持 New API、One API、Sub2API 和[自定义 JSON 映射](releases/v0.0.17.md)。再次查询可从「管理站点」手动刷新。请勿把密钥放进网址。

**需要定时更新**时，在连接页为四家密钥服务或 Claude Code 的账号点击「授权并开启」，停止时点击「撤销授权」。单次测试不会开启后台监控。「设置 → 通用 → 登录 Windows 时启动」只控制托盘自启。

## 看懂用量面板

- **悬停**用量环，查看剩余额度或最近一次余额。读数标记过期时需要新样本，缺少数据时不能按零计算。
- **单击**用量环，查看趋势。打开「重置时间线」可以按本地时间查看未来 24 小时的重置顺序。用量节奏对比最近一次有效读数的已用比例和周期经过比例。
- **右键**用量环，进入设置或退出。主任务栏没有安全空位时，请到通知区域或隐藏图标菜单里找 AgentMochi。

## 查看每日 Token 用量

在「设置 → 用量统计 → 日报」导入 `ccusage` 每日 JSON 文件，预览后保存。程序仅保存日期和计数，无需扫描会话正文。新导入的报告会替换上一份。

<p align="center">
  <img src="releases/statistics.png" width="720" alt="七天日报示例。11 月 26 日没有报告，11 月 28 日确认为零用量。" />
</p>

7 天、30 天的范围都以报告最后一天为终点。横线表示缺报，数字 0 表示当天有记录且用量为零。详见[格式与大小限制](releases/v0.0.19.md)。

## 共享屏幕与本地隐私

共享前打开「设置 → 通用 → 隐私模式」，保存后检查面板。任务栏、用量面板、账号详情和新提醒会隐藏账号名称与金额，管理页面也会遮挡。已经送达的系统通知、终端输出、文件及其他应用仍可能显示敏感信息。

服务密钥和中转站密钥由当前 Windows 用户的 DPAPI 保护。账号名称、设置和历史可在本机文件中读取。请妥善保管 `%APPDATA%\AgentMochi`，卸载后仍会保留这些[本地数据](local-data.md)。

## 校验下载文件

安装器和主程序暂未使用 Windows Authenticode 证书，系统可能提示未知发布者。将 [SHA256SUMS](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.20/SHA256SUMS) 和下载的包放在同一目录。需要手动核对时，在该目录打开 PowerShell 执行以下命令。便携版请替换第一行中的文件名。

```powershell
Get-FileHash -Algorithm SHA256 -LiteralPath .\AgentMochi-v0.0.20-windows-x64-setup.exe
Get-Content -LiteralPath .\SHA256SUMS
```

按完整文件名找到对应行，逐位比对 64 位十六进制摘要。结果不同请停止安装。摘要一致说明文件与清单相符，Windows 发布者身份仍需另行验证。

## 更新与回退

在「设置 → 更新 → 检查更新」手动检查。每日检查默认关闭。程序会验证更新清单签名、下载文件长度和 SHA-256，下载与运行安装程序由你决定。两个安装版之间升级后，可以从开始菜单「还原上一版」回退一次。便携版请保留旧目录。更换路径前先在旧版关闭自启，再从新版重新开启。

## 常见问题

| 情况 | 处理方式 |
| --- | --- |
| 添加成功但没有读数 | 确认账号已启用，到「连接与授权」检查对应账号及数据来源，授权测试一次。 |
| Claude Code 一直等待或显示过期 | 等 Claude Code 传入新的额度事件。重复读取旧样本会保留原时间。 |
| 没有检测到 Codex 或 Copilot | 点「浏览…」选择本机程序，确认完整路径和登录归属。 |
| 账号管理页被遮挡 | 在「通用」关闭隐私模式并保存。 |
| 找不到入口 | 展开主任务栏并检查隐藏图标，也可以再次双击 AgentMochi 唤回面板。 |

仍有问题时，请在 [GitHub Issues](https://github.com/chukui2005/AgentMochi/issues) 提供应用版本、Windows 版本、显示缩放、服务名称和复现步骤。提交前移除密钥、账号名称、私人地址、配置文件和会话内容。
