# AgentMochi

[简体中文](README.zh-CN.md) · [Build](docs/build.md) · [OpenSpec tasks](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

A Windows x64 quota monitor under development. Start the v0.0.6 [Windows tray](docs/tray.md) with `agentmochi tray`. Right-click the icon to manage sign-in startup or exit. The tray runs offline. See the [roadmap](ROADMAP.md) for background refresh and taskbar quotas.

See [unified CLI commands and GLM Coding Plan usage](docs/cli.md). Use `agentmochi providers` to check coverage and `agentmochi status --json` to read local snapshots. See [Claude Code and Codex](docs/quota.md) for subscription setup. Run `agentmochi --help` for commands. Offline tests use simulated responses. Live account validation is pending.

[Local data guide](docs/local-data.md) · [Balance queries](docs/balance.md)

Build with stable Rust (MSVC) and Visual Studio C++ Build Tools with the Windows SDK.

```powershell
cargo build --workspace --release --locked
.\target\release\agentmochi.exe --version
```

[Apache-2.0](LICENSE) · [Dependency licenses](docs/licenses.md)
