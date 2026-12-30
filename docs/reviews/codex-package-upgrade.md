# Microsoft Store 版 Codex 升级验收

2026-12-30，Windows 11 x64。基线为 `88afb28`，应用版本仍为 v0.1.2，本次为未发布变更。对照[监控规格](../../openspec/changes/follow-codex-package-upgrades/specs/runtime-monitoring/spec.md)与[连接页规格](../../openspec/changes/follow-codex-package-upgrades/specs/account-onboarding/spec.md)。

## 用户界面

在同一台机器上用虚构账号和同一条模拟路径，按 824 × 574、100% 缩放离屏绘制。基线只替换测试数据里的短路径。确认页现在按目录换行，并说明升级后延续监控的条件。[英文等待状态](codex-package-upgrade/waiting.png)保留立即刷新和停止监控入口。

| 修改前 | 修改后 |
| --- | --- |
| ![旧版文件扩展名另占一行](codex-package-upgrade/before.png) | ![新版完整显示文件名](codex-package-upgrade/after.png) |

## 复现与复测

使用临时目录、测试密文和模拟登录回调。先确认旧版在版本目录消失后误报需要授权，再检查升级、等待和拒绝三类结果。

| 条件 | 结果 |
| --- | --- |
| 旧目录消失、旧文件保留、连续升级并重启 | 只读当前注册版本。原登录匹配且读取成功后写入新绑定。已打开的设置窗口可沿用同一授权刷新。 |
| 旧授权包含 8.3 父目录名 | 初次修复仍会误判安装盘变化。改为展开仍存在的短路径前缀，删除旧程序后也能识别同一目录。 |
| 版本目录本身使用 8.3 别名 | 初次修复未保存展开后的路径。改为同版本核对摘要和登录成功后保存长路径，保留授权代次。重复读取不重写密文，移走旧版本目录后仍可升级。 |
| 授权文件可读但被另一个句柄禁止替换 | 原先快照会提前显示新时间。用 Windows 文件共享锁复测，锁定期间保留旧成功时间和读数。解锁后到期重试并保存新版本，再次尝试旧版本会暂停。 |
| 注册空档、新文件缺失、被占用或大小为零 | 初次修复会将空文件当成程序变更。复测保留上次读数、原授权和正常刷新间隔，文件就绪后自动恢复。 |
| 同版本替换、降级、安装根目录或架构不符、来源不可信 | 不启动替代程序，暂停并要求重新确认。[Windows 的包篡改标记](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.packagestatus.tampered)优先于等待状态。测试注入不可信的注册结果，未破坏真实包。 |
| 登录变化、撤销、同一账号重新授权、服务限流和超时 | 不覆盖旧授权或把其他登录的用量写给原账号。旧窗口不能使用重建后的授权，手动刷新不能绕过限流。 |
| 非商店 Codex、独立 Copilot 运行时 | 文件临时被占用时等候重试。文件移动或内容变化时不搜索同名程序。Claude 桥接和密钥接入不使用该绑定。 |

## 验证范围

- 本机只读检查当前用户的 Store 包注册、来源、状态、安装目录和程序位置。用模拟低版本路径核验选取结果。没有启动候选程序、更新真实 Codex 或查询真实账号。
- 格式、Clippy、锁定依赖的工作区测试、文字图标、打包脚本、文档链接及 OpenSpec 严格校验均通过。Windows x64 静态构建和未签名候选包通过离线检查，没有签名、安装或发布。
- 可运行 `cargo test --locked -p agentmochi-cli --lib monitor::runtime::tests` 复测授权行为。安装了对应商店包的 Windows x64 机器可另跑 `cargo test --locked -p agentmochi-cli --lib registered_store_codex_has_a_native_runtime -- --ignored` 做只读核对。
- 升级前已暂停的授权不能区分登录变化和路径失效，仍需核实账号后重新授权一次。旧绑定如果只留下已删除目录的短别名，无法确认旧版本时也不推断版本。
