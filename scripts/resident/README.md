# Windows 后台占用对照

测量 AgentMochi 的 `MonitorService`。探针每秒模拟一次托盘读取，不启动界面，不接管正在运行的程序。已用于 v0.0.25、v0.0.26、v0.0.29 和 v0.0.30，跨版本复测要核对公开接口、快照和 SQLite 表结构。结果不包含 Explorer、窗口绘制、真实登录或联网刷新。

## 复现

需要支持 `PROCESS_MEMORY_COUNTERS_EX2` 的 Windows 11 x64、64 位 Python 3.10+ 和相同的 Rust MSVC 工具链。Python 只用标准库。以下 PowerShell 命令从 v0.0.26 仓库根目录执行，假设 v0.0.25 源码位于相邻目录 `..\AgentMochi-v25`。

```powershell
cargo build --locked --release --manifest-path ..\AgentMochi-v25\Cargo.toml --target-dir target\resident\v25 -p agentmochi-cli --lib --bin agentmochi
python scripts\resident\benchmark.py build v25 --deps target\resident\v25\release\deps

cargo build --locked --release --target-dir target -p agentmochi-cli --lib --bin agentmochi
python scripts\resident\benchmark.py build v26

python scripts\resident\benchmark.py run v25 v26 --warmup 3 --seconds 20 --repeat 2
```

每次先用 Cargo 构建对应版本的库和 CLI，再用 `build` 链接探针。标签仅用于命名，不会切换源码。默认从 `target/release/deps` 选取各库最新的 rlib。已有构建可通过 `--deps` 指定同版本独立目录，避免混用旧库。探针、临时配置和报告均在 `target/resident/` 下，默认报告为 `results.json`，可用 `--out compare.json` 更名。

## 读数

- 每轮新建 9 个虚构账号，其中 6 个有缓存。监控未授权，自动更新关闭。默认保留生产 HTTP 客户端初始化路径。加 `--offline-transport` 会换成拒绝请求的模拟传输，不能用于比较 HTTP 初始化开销。
- 默认依次运行 `normal`（66 行）和 `dense`（8 天、每 180 秒采样，共 23,040 行）。可用 `--scenario dense` 单测。偶数轮反向运行各版本，减少顺序影响。
- `first_panel_ms` 从创建服务计至首份面板就绪，`launch_ready_ms` 还包括启动进程、读取面板和管道通信。`stop_ms` 仅计服务停止，`stop_to_exit_ms` 计至进程退出。
- 预热后每秒采样。`cpu_percent` 按整机逻辑核数归一化，`single_core_percent` 按单核计。`private_ws` 是私有工作集字节数，`commit` 是提交字节数。线程与句柄均按进程统计。短测受系统调度影响，建议比较多轮中位数。

## v0.0.29 与 v0.0.30 的正式构建参数

先在两版各自的源码目录运行构建脚本。每次构建完成后，从 v0.0.30 仓库运行下列对应的链接命令。示例使用相邻的两份源码和各自的默认 target 目录。若共用编译缓存，请在切换版本前先链接好基线探针，避免链接到后构建的库。构建和链接均使用相同的 x64 MSVC 工具链。

~~~powershell
# 分别在两个源码目录中执行
pwsh -NoProfile -File packaging/Build-WindowsRelease.ps1

# 以下命令在 v0.0.30 目录中执行
python -B scripts/resident/benchmark.py build v29 --static-msvc --deps ../AgentMochi-v29/target/x86_64-pc-windows-msvc/release/deps
python -B scripts/resident/benchmark.py build v30 --static-msvc --deps target/x86_64-pc-windows-msvc/release/deps
python -B scripts/resident/benchmark.py run v29 v30 --scenario dense --offline-transport --warmup 120 --seconds 600 --out comparison.json
~~~

结果在 target/resident/comparison.json。每版预热 120 秒，再逐秒记录 600 秒，包括起点。探针保留两版都支持的面板和设置读取方式。程序内实际托盘刷新已在 v0.0.30 合并读取。面板与精灵的原生窗口测量另见 [v0.0.30 验收记录](../../docs/reviews/v0.0.30.md)。
