# AgentMochi 麻薯

[English](README.md) · [产品需求](docs/README.md) · [构建与测试](docs/build.md) · [开发进度](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

AgentMochi 是 Windows x64 上的 AI 额度工具。v0.0.8 新增[任务栏额度摘要](docs/summary.md)。运行 `agentmochi tray` 启动[托盘](docs/tray.md)，用 `agentmochi summary pins kimi deepseek` 设置置顶顺序。告急服务可临时占用一格，解除后自动恢复原顺序。

摘要读取本地数据。[后台采集与历史](docs/monitor.md)需另行授权。以已配置的账号 7 为例，在交互终端确认 `agentmochi monitor enable 7` 后启用，运行 `agentmochi monitor disable 7` 撤销。后续安排见[路线图](ROADMAP.md)。

查看[统一命令和智谱 GLM 套餐用量](docs/cli.md)。使用 `agentmochi providers` 查看支持范围，使用 `agentmochi status --json` 读取本地快照。订阅账号配置见 [Claude Code 和 Codex](docs/quota.md)。已完成模拟测试，真实账号尚待对账。

[本地配置](docs/local-data.md) · [余额查询](docs/balance.md) · [协作规范](docs/agent/collaboration.md)

```powershell
cargo run --locked -- --version
```

[Apache-2.0 许可证](LICENSE) · [依赖清单](docs/licenses.md)
