# AgentMochi

[简体中文](README.zh-CN.md) · [Build](docs/build.md) · [OpenSpec tasks](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

AgentMochi is a Windows x64 quota monitor. Start the [tray](docs/tray.md) with `agentmochi tray`. Hover over a [quota tile](docs/summary.md) for a quick reading, click for [account details](docs/panel.md), or right-click to refresh a specific account. Open [settings and account management](docs/settings.md) from the tray or summary menu. Confirming a single refresh does not enable background monitoring.

Planned [character alerts](docs/ai-characters.md) give each AI model a distinct anime-style female persona. Characters appear briefly in the lower-right corner only when a quota alert starts or escalates. AgentMochi is independent of the providers.

The strip reads local data. To opt in to [background refresh and history](docs/monitor.md) for an existing account such as 7, confirm `agentmochi monitor enable 7` in a terminal. Run `agentmochi monitor disable 7` to revoke access. See the [roadmap](ROADMAP.md) for upcoming features.

0.0.12 adds [risk forecasts and alerts](docs/alerts.md) and per-service [AI-girl characters](docs/characters.md) (temporary placeholder art pending final design). Toast and character channels can be disabled independently.

See [unified CLI commands and GLM Coding Plan usage](docs/cli.md). Use `agentmochi providers` to check coverage and `agentmochi status --json` to read local snapshots. See [Claude Code and Codex](docs/quota.md) for subscription setup. Run `agentmochi --help` for commands. Offline tests use simulated responses. Live account validation is pending.

[Local data guide](docs/local-data.md) · [Balance queries](docs/balance.md)

Build with stable Rust (MSVC) and Visual Studio C++ Build Tools with the Windows SDK.

```powershell
cargo build --workspace --release --locked
.\target\release\agentmochi.exe --version
```

[Apache-2.0](LICENSE) · [Dependency licenses](docs/licenses.md)
