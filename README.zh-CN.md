# AgentMochi 麻薯

[English](README.md) · [产品需求](docs/README.md) · [构建与测试](docs/build.md) · [开发进度](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

Windows x64 上的 AI 额度工具。v0.0.7 支持[后台采集与本地历史](docs/monitor.md)。在交互终端执行 `agentmochi monitor enable 7` 授权已配置的示例账号，再用 `agentmochi tray` 启动[托盘](docs/tray.md)。默认不启用后台采集，运行 `agentmochi monitor disable 7` 可撤销。任务栏额度摘要见[路线图](ROADMAP.md)。

查看[统一命令和智谱 GLM 套餐用量](docs/cli.md)。使用 `agentmochi providers` 查看支持范围，使用 `agentmochi status --json` 读取本地快照。订阅账号配置见 [Claude Code 和 Codex](docs/quota.md)。已完成模拟测试，真实账号尚待对账。

[本地配置](docs/local-data.md) · [余额查询](docs/balance.md) · [协作规范](docs/agent/collaboration.md)

```powershell
cargo run --locked -- --version
```

[Apache-2.0 许可证](LICENSE) · [依赖清单](docs/licenses.md)
