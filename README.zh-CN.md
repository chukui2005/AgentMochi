# AgentMochi

**Windows x64 开发预发布** · [下载 v0.0.20](https://github.com/chukui2005/AgentMochi/releases/tag/v0.0.20) · [安装、校验和回退](docs/releases/distribution.md) · [图形化接入](docs/releases/v0.0.16.md)

安装版从开始菜单打开，便携版解压到独立目录。切换前请先退出旧托盘实例。在「设置 → 更新」手动检查或开启每日检查。下载需要确认，程序会校验清单签名和文件摘要。本版没有 Windows Authenticode 证书。

[中转站](docs/releases/v0.0.17.md) · [用量节奏、订阅和隐私](docs/releases/v0.0.18.md) · [Token 统计与服务状态](docs/releases/v0.0.19.md) · [更新说明](docs/releases/v0.0.20.md)

在「设置 → 添加账号」保存本地账号，再到「连接与授权」确认目标地址或本机程序并测试。后台监控和「通用 → 登录 Windows 时启动」分别开启。公开包使用服务缩写，不附带外置高清皮肤。

[English](README.md) · [产品需求](docs/README.md) · [构建与测试](docs/build.md) · [开发进度](openspec/changes/add-agentmochi-windows-mvp/tasks.md) · [原生界面预览](docs/reviews/native-ui/README.md)

AgentMochi 是 Windows x64 上的 AI 额度工具。双击 `agentmochi.exe` 打开仪表盘，或运行 `agentmochi tray` 静默启动[托盘](docs/tray.md)。支持悬停查看[额度摘要](docs/summary.md)、左键打开仪表盘并进入[账号明细](docs/panel.md)、右键刷新指定账号，以及从托盘或摘要打开[设置与账号管理](docs/settings.md)。确认一次刷新不会启用后台采集。

[精灵提醒](docs/ai-characters.md) 为各家模型设计独立的拟人形象，仅在额度预警或升级时于屏幕右下角短暂出现。项目与各服务商无官方关联。

摘要读取本地数据。[后台采集与历史](docs/monitor.md)需另行授权。以已配置的账号 7 为例，在交互终端确认 `agentmochi monitor enable 7` 后启用，运行 `agentmochi monitor disable 7` 撤销。v0.0.12 起提供[风险预测与提醒](docs/alerts.md)，并按服务绑定独立的 [精灵](docs/characters.md)，可[安装本地皮肤](docs/skins.md)。后续安排见[路线图](ROADMAP.md)。

查看[统一命令和智谱 GLM 套餐用量](docs/cli.md)。使用 `agentmochi providers` 查看支持范围，使用 `agentmochi status --json` 读取本地快照。订阅账号配置见 [Claude Code 和 Codex](docs/quota.md)。已完成模拟测试，真实账号尚待对账。

[本地配置](docs/local-data.md) · [余额查询](docs/balance.md) · [协作规范](docs/agent/collaboration.md)

```powershell
cargo run --locked -- --version
```

[Apache-2.0 许可证](LICENSE) · [依赖清单](docs/licenses.md)
