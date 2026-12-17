# Windows 构建

使用 Windows 10/11 x64，安装 Visual Studio Build Tools 的“使用 C++ 的桌面开发”和 Windows SDK。通过 rustup 安装 stable-x86_64-pc-windows-msvc 及 rustfmt、clippy。验证环境为 Rust 1.99.1。

在仓库根目录打开 PowerShell。第一次下载依赖需要联网，无需提供服务账号。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --workspace --locked
.\target\release\agentmochi.exe --version
```

命令应依次成功，最后输出 AgentMochi 和 Cargo.toml 工作区版本号。CI 在 Windows 运行同一组检查。清洁构建可在全新的源码副本运行上述命令，避免复用 target 产物。
