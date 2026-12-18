# AgentMochi 麻薯

[English](README.md) · [产品需求](docs/README.md) · [构建与测试](docs/build.md) · [开发进度](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

面向 Windows x64 的 AI 额度工具。在 v0.0.6 中运行 `agentmochi tray` 启动 [Windows 系统托盘](docs/tray.md)。右键图标可管理登录自启或退出。托盘离线运行，后台刷新与任务栏额度见[版本路线图](ROADMAP.md)。

查看[统一命令和智谱 GLM 套餐用量](docs/cli.md)。使用 `agentmochi providers` 查看支持范围，使用 `agentmochi status --json` 读取本地快照。订阅账号配置见 [Claude Code 和 Codex](docs/quota.md)。已完成模拟测试，真实账号尚待对账。

[本地配置](docs/local-data.md) · [余额查询](docs/balance.md) · [协作规范](docs/agent/collaboration.md)

```powershell
cargo run --locked -- --version
```

[Apache-2.0 许可证](LICENSE) · [依赖清单](docs/licenses.md)
