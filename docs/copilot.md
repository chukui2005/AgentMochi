# GitHub Copilot 额度读取

[图形界面接入指南](getting-started.zh-CN.md#连接服务) · [连接与授权](settings.md) · [服务核验表](providers.md)

以下是命令行和数据格式参考。日常添加账号和测试连接可直接在设置中完成。

[统一命令](cli.md) · [核验表](providers.md) · [调研复核](provider-research.md#github-copilot任务-210)

Task 2.10 接入官方 GitHub Copilot SDK 的 `account.getQuota`。离线测试全部使用虚构样例与模拟 Runtime 工厂，不计真实账号对账；真实 Copilot 账号仍需按[核验表](providers.md)补充证据。

## 运行时要求

官方 `copilot-sdk` Rust 包（本项目锁定 `2.0.16-preview.5`，MIT，Rust 1.94+）默认在构建时下载并内嵌原生 Copilot Runtime。为避免构建期网络下载、不可审计的二进制膨胀和离线构建失败，本项目只启用 SDK 的 `runtime` 特性并在 `.cargo/config.toml` 设置 `COPILOT_SKIP_CLI_DOWNLOAD=1`。运行时需要用户显式提供来自官方 [Copilot CLI releases](https://github.com/github/copilot-cli/releases) 发布包中、与 SDK 版本兼容的 `copilot-runtime.exe`（Windows 平台 prebuild），在连接页核对完整路径。使用 CLI 时通过参数传入绝对路径。

SDK 使用当前本机 GitHub Copilot CLI/Runtime 已登录的账号（或用户在 SDK 外部配置的环境变量/OAuth/BYOK），AgentMochi 不读取、不保存 GitHub 凭据、OAuth 令牌、会话正文或 Runtime 日志。

单次查询不保存程序路径。开启监控后，Windows 会加密保存用户确认的路径、文件摘要和登录指纹。文件暂时被占用时，应用会稍后重试。独立的 `copilot-runtime.exe` 移动或被新版本替换后，请核对来源和登录并重新授权。

## 未绑定自动监控时的单次查询

```powershell
$mochi = ".\target\release\agentmochi.exe"
$runtime = "C:\Tools\copilot\prebuilds\win32-x64\copilot-runtime.exe"
& $mochi refresh 4 --copilot-runtime $runtime
& $mochi status --json
```

- 仅在交互终端、先核对权限提示后才会启动 runtime。提示包含账号 ID/别名、Runtime 绝对路径，并要求用户确认当前 GitHub Copilot 登录与别名一致。非交互、管道输入或回答非 `y` 时取消，不启动 runtime、不写快照。
- 仅接受绝对盘符路径、无 `..` 的上溯、文件名为 `copilot-runtime.exe` 且真实存在的文件；不验证数字签名，由用户保证来源可信。
- 成功后将白名单额度指标写入 `snapshots\github_copilot\<账号 ID>.json`，`status --json`、任务栏摘要、托盘明细与本地历史读取该安全快照；不写入别名、路径、凭据或上游正文。
- 手动刷新仍受持久化的 429 等待限制；等待期内不启动 runtime。超时（15 秒）、鉴权失败、限流与其他 SDK/运行时错误只映射为固定安全类别；失败保留旧成功指标与时间并标记 `stale`，鉴权失败标为 `needs_auth`。
- `providers` 与 `refresh` 参数错误会提示需要的 `--copilot-runtime`；`add-key` 不适用于 Copilot（使用本机已登录的 Copilot Runtime）。

## 解析与显示

`quotaSnapshots` 的每个条目独立保存，不合并不同配额类型：

| 字段 | 处理 |
| --- | --- |
| `quota_type` | `quotaSnapshots` 的键，仅接受安全 ASCII 字符，最长 64 |
| `entitlement_requests` | 原始权益请求数；`-1` 保留为无限量哨兵，缺失为 `null` |
| `used_requests` | 已用请求数，非负；缺失为 `null`，不补零 |
| `remaining_percentage` | 直接采用 `remainingPercentage`（0–100），不再次取反；缺失为未知 |
| `unlimited` | `isUnlimitedEntitlement == true` 或 `entitlementRequests == -1`；摘要显示 `∞`，明细明确写无限量 |
| `reset_at_unix` | `resetDate` 接受 `YYYY-MM-DD` 或带 `Z`/`±HH:MM` 的 RFC 3339 并换算 UTC 秒；其他文本丢弃为未知 |

零次（如 `entitlementRequests=0, usedRequests=0, remainingPercentage=0`）是有效样本，不等同于缺失；缺失字段保持 `null`，不触发耗尽。摘要、明细、状态和后续 v0.0.12 风险引擎共用同一份安全指标。

## 限制与未覆盖

- 未用真实 Copilot 账号、真实 `copilot-runtime.exe` 或 IDE/账户页对账；`account.getQuota` 与 `resetDate` 在官方 SDK 中仍标注为实验性线协议，官方 issue 记录过 `resetDate` 返回请求时间戳的问题。实测时需记录 Copilot 套餐、Runtime 版本、SDK 版本、时区、used/entitlement、remainingPercentage 与重置时间。
- v0.0.23 起可在[设置中开启自动监控](monitor.md#codex-与-github-copilot)。已绑定账号请在「连接与授权」点「立即刷新」。程序与登录指纹不进入快照或历史。
- SDK 未公开可靠的 HTTP 429 `Retry-After` 时，限流记录为通用等待，不能读取上游正文或头。
- 不调用未公开用户接口、不抓取浏览器会话、不修改 Copilot CLI 配置。
