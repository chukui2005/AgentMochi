# AgentMochi

**Windows x64 development pre-release** · [v0.0.20 downloads](https://github.com/chukui2005/AgentMochi/releases/tag/v0.0.20) · [Install and verify](docs/releases/distribution.md) · [Connection guide](docs/releases/v0.0.16.md)

Choose per-user Setup or extract the portable ZIP into a separate folder. Exit the old tray instance before switching. **Settings → Updates** verifies signed releases and lets you opt into daily checks. Files only download on request. No Windows Authenticode certificate.

[Relay queries](docs/releases/v0.0.17.md) · [Usage pace, plans and privacy](docs/releases/v0.0.18.md) · [Token totals and service health](docs/releases/v0.0.19.md) · [What's new](docs/releases/v0.0.20.md)

In **Settings → Add account**, save a local account. Open **Connections** to verify the target or local executable and authorize one test. Background monitoring and **General → Start when I sign in** are separate opt-ins. Development packages use text marks and exclude external HD artwork.

[简体中文](README.zh-CN.md) · [Build](docs/build.md) · [OpenSpec tasks](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

AgentMochi is a Windows x64 quota monitor. Double-click agentmochi.exe to open the dashboard or start the [tray](docs/tray.md) with `agentmochi tray`. Click the [quota ball](docs/summary.md) for trends and resets, then open [account details](docs/panel.md) for individual readings. Right-click for the tray menu. Open [settings and account management](docs/settings.md) from the tray or summary menu. Confirming a single refresh does not enable background monitoring.

[Sprites](docs/ai-characters.md) appear briefly in the lower-right corner only when a quota alert starts or escalates. AgentMochi is independent of the providers.

The strip reads local data. To opt in to [background refresh and history](docs/monitor.md) for an existing account such as 7, confirm `agentmochi monitor enable 7` in a terminal. Run `agentmochi monitor disable 7` to revoke access. See the [roadmap](ROADMAP.md) for upcoming features.

0.0.12 adds [risk forecasts and alerts](docs/alerts.md) and per-service [sprites](docs/characters.md) with [local skins](docs/skins.md). Toast and sprite channels can be disabled independently.

See [unified CLI commands and GLM Coding Plan usage](docs/cli.md). Use `agentmochi providers` to check coverage and `agentmochi status --json` to read local snapshots. See [Claude Code and Codex](docs/quota.md) for subscription setup. Run `agentmochi --help` for commands. Offline tests use simulated responses. Live account validation is pending.

[Local data guide](docs/local-data.md) · [Balance queries](docs/balance.md)

Build with stable Rust (MSVC) and Visual Studio C++ Build Tools with the Windows SDK.

```powershell
cargo build --workspace --release --locked
.\target\release\agentmochi.exe --version
```

[Apache-2.0](LICENSE) · [Dependency licenses](docs/licenses.md)
