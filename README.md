# AgentMochi

[简体中文](README.zh-CN.md) · [Build](docs/build.md) · [OpenSpec tasks](openspec/changes/add-agentmochi-windows-mvp/tasks.md)

A Windows x64 quota monitor under development. Version 0.0.4 adds [Claude Code and Codex quota windows](docs/quota.md) alongside balance queries for DeepSeek, Kimi (China) and OpenRouter. Run `agentmochi --help` for commands. Offline tests use simulated responses. Live account validation and desktop views are pending.

[Local data guide](docs/local-data.md) · [Balance queries](docs/balance.md)

Build with stable Rust (MSVC) and Visual Studio C++ Build Tools with the Windows SDK.

```powershell
cargo build --workspace --release --locked
.\target\release\agentmochi.exe --version
```

[Apache-2.0](LICENSE) · [Dependency licenses](docs/licenses.md)
