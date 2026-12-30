# Claude Code 与 Codex 额度读取

如果希望用量球定时刷新，见[设置中的自动监控](monitor.md#codex-与-github-copilot)。[Codex OAuth](monitor.md#codex-oauth) 在设置中单独确认。以下为手动命令说明，Codex 命令只通过本机程序查询，适用于没有绑定自动监控的账号。

[图形界面接入指南](getting-started.zh-CN.md#连接服务) · [连接与授权](settings.md) · [服务核验表](providers.md)

以下是命令行和数据格式参考。日常添加账号和测试连接可直接在设置中完成。

[接口调研](provider-research.md) · [核验表](providers.md) · [余额查询](balance.md)

0.0.4 增加两个本地额度命令：

- `agentmochi claude-bridge <账号 ID>`：由用户**手动**加入 Claude Code `statusLine`，从 stdin 读取有界 JSON，只保存 `rate_limits.five_hour`、`rate_limits.seven_day` 的 `used_percentage` 和 Unix 秒 `resets_at`。不输出任何内容，可和现有状态栏脚本并用。
- `agentmochi quota <账号 ID>`：Claude 账号只重读最近一次白名单样本，不更新时间戳、不联网；Codex 账号必须加 `--codex-exe <绝对 codex.exe 路径>`，在交互终端明确确认当前登录对应别名和路径后，单次启动本地 app-server 读取额度。

两家都复用 `agentmochi-core` 的 `QuotaWindow`，剩余百分比只在 `0 <= used_percent <= 100` 时按 `100 - used_percent` 计算；未知值保持 `null`，不补零。输出包含最紧窗口摘要、全部明细、Unix 秒 UTC 时间，部分有效窗口保留。

## 1. 账号配置

`%APPDATA%\AgentMochi\config.json` 的完整虚构示例（0.0.4 仍需手动编辑，见任务 2.11 与 6.1）：

```json
{
  "schema_version": 1,
  "refresh_seconds": 180,
  "accounts": [
    { "id": 1, "provider": "claude_code", "alias": "Claude 个人", "enabled": true },
    { "id": 2, "provider": "codex", "alias": "Codex 工作", "enabled": true }
  ]
}
```

`enabled` 为 `false` 的账号在桥接和查询中一律拒绝，不读取样本、不启动进程。`refresh_seconds` 决定[后台采集](monitor.md)间隔，也用于判断 Claude 样本是否超过两个周期未更新；默认 180 秒，即超过 360 秒无新事件视为过期。

## 2. Claude Code 桥接与 statusLine

### 2.1 实际配置示例

在 Claude Code 的用户设置（例如 `C:\Users\me\.claude\settings.json`）中手动加入 `statusLine`。为了同时保留已有状态栏，下面的 PowerShell 7 示例用一个包装脚本读取一次 stdin，把同一份 JSON 分别交给 `claude-bridge` 和旧状态栏脚本：

```json
{
  "statusLine": {
    "type": "command",
    "command": "pwsh -NoProfile -File C:\\Users\\me\\.claude\\statusline.ps1"
  }
}
```

`C:\Users\me\.claude\statusline.ps1`（路径按本机调整）：

```powershell
[Console]::InputEncoding = [Console]::OutputEncoding = $OutputEncoding = [Text.UTF8Encoding]::new($false)
$raw = [Console]::In.ReadToEnd()
# 安装版默认路径。便携版请换为实际路径，账号编号 1 请换为连接页所选的本地编号。
$raw | & "$env:LOCALAPPDATA\Programs\AgentMochi\agentmochi.exe" claude-bridge 1 | Out-Null
# 用新进程把 JSON 送到原脚本的标准输入，保留其输出。
$raw | pwsh -NoProfile -File "C:\Users\me\.claude\existing-statusline.ps1"
```

如果没有旧状态栏，`claude-bridge` 单独使用不会输出任何文本，Claude Code 的状态栏会为空；这是有意保持静默，避免污染或回显会话内容。`claude-bridge` 不修改 Claude Code 配置，也不读取其凭据或日志。

以下演示会写入虚构样本。仅在独立测试配置中运行，避免覆盖现有账号的真实读数。

```powershell
$mochi = ".\target\release\agentmochi.exe"
$sample = '{"rate_limits":{"five_hour":{"used_percentage":63,"resets_at":1800003600},"seven_day":{"used_percentage":88,"resets_at":1800600000}}}'
$sample | & $mochi claude-bridge 1
& $mochi quota 1
```

### 2.2 保存内容与规则

样本按账号隔离保存在 `%APPDATA%\AgentMochi\quota\claude\<账号 ID>.json`，文件锁为同目录的 `<账号 ID>.lock`。只写入以下白名单字段：

```json
{
  "schema_version": 1,
  "account_id": 1,
  "observed_at_unix": 1800000000,
  "windows": [
    {
      "limit_id": "five_hour",
      "duration_minutes": 300,
      "reset_at_unix": 1800003600,
      "used_percent": "63"
    },
    {
      "limit_id": "seven_day",
      "duration_minutes": 10080,
      "reset_at_unix": 1800600000,
      "used_percent": "88"
    }
  ]
}
```

- 不保存原始 stdin、`session_id`、`context_window`、工作区路径或任何未列入白名单的字段。
- stdin 最多接受 64 KiB，超出、非 UTF-8 或无效 JSON 都静默忽略。
- 每次有效事件**整体替换**本次的两个窗口；本次缺失的窗口在 `quota` 中显示未知，不继承旧窗口数据。
- 完全无效的事件（没有任何有效 `used_percentage`）不覆盖已有成功样本，也不更新时间戳。
- 在文件锁内拒绝 `now` 早于已保存 `observed_at_unix` 的乱序事件；不按用量单调性推断，避免无 `resets_at` 的窗口卡死。
- 原子写入：先写同目录临时文件并同步，再替换目标文件。
- 任何错误、禁用账号、非 Claude 账号都静默返回，不写文件、不输出文本。

### 2.3 `quota` 只读规则

`agentmochi quota <账号 ID>` 对 Claude 只重读最近样本，不写文件、不更新时间戳、不发起请求：

- 没有样本：`status` 为 `waiting`，两个窗口显示 `used_percent: null`、`remaining_percent: null`。
- 样本有效且未过期：`status` 为 `ok`。
- 样本超过 `2 * refresh_seconds`，或任一有数据的窗口 `reset_at_unix <= 当前时间`：`status` 为 `expired`，`stale` 为 `true`，仍显示上次记录和原 `observed_at_unix`。
- 某个窗口缺失：该窗口显示未知，另一个有效窗口照常保留，不补零、不触发耗尽。

## 3. Codex 本地 app-server

### 3.1 命令与确认

```powershell
$codex = "C:\Users\me\AppData\Local\Programs\codex\codex.exe"
& $mochi quota 2 --codex-exe $codex
```

- 请自行核对官方客户端来源。工具仅检查路径和文件名，不验证数字签名。只允许启用的 Codex 账号；不带 `--codex-exe`、相对路径、UNC 路径（`\\server\share\...`）、设备路径（`\\?\...`、`\\.\...`）、非 `codex.exe` 文件名或不存在的文件都会在确认前拒绝。
- 必须运行在交互终端。程序先显示账号别名和绝对路径，明确说明“仅本次、不保存路径、仅当前登录由用户确认、不读取凭据或日志、不猜测账号身份”，用户输入 `y` 后才启动。管道或非终端输入一律取消，不启动进程。
- 单次执行，不持久化路径、额度或任何响应；不读取 Codex 凭据、登录文件或会话日志，不修改第三方配置。
- 无 shell 启动：`Command::new(codex.exe)` 加参数 `app-server`，stdin/stdout 管道，stderr 丢弃。总超时 15 秒，单行上限 64 KiB，累计上限 256 KiB；任何错误、超时或提前关闭都会 kill 并 wait 子进程。

### 3.2 协议顺序

1. `initialize`（`clientInfo.name = "agentmochi"`），等待同 id 响应。
2. `initialized` 通知。
3. `account/read`，参数 `refreshToken: false`。`account` 为 `null` 输出 `status: "needs_auth"`；`type` 为 `apiKey` 或未知类型输出 `status: "unsupported"`，不再继续请求额度。
4. `account/rateLimits/read`，解析 `result.rateLimits` 与可选 `result.rateLimitsByLimitId`。

等待响应时按 JSON-RPC id 匹配，忽略通知、其他 id 的响应以及带 `method` 的同 id 服务端请求。协议错误、非 JSON、超长响应和超时都只返回固定中文错误，不输出原始行、上游错误文本或账号身份字段。

### 3.3 解析与去重

- `rateLimits` 默认快照和 `rateLimitsByLimitId` 按 `limitId` 合并去重；同一 `limitId` 的重复快照会合并有效窗口与积分，不会因为先出现空值而丢掉后出现的有效数据。
- 主、次窗口分别读取 `usedPercent`、`windowDurationMins`、`resetsAt`。`windowDurationMins` 是实际窗口长度，不按固定 5 小时或 7 天假设；`usedPercent` 缺失或超出 0–100 时保持未知，不补零。
- 积分单列，不按固定汇率换算：`credits` 中区分 `missing`（无积分对象）、`unlimited`（`unlimited: true`）、`zero`（余额为 0）、`available`（有余额）和 `unknown`。
- 单个窗口或单个限制损坏时保留其余有效数据；全部无效返回“没有可用的额度数据”。

## 4. 输出示例

成功时标准输出是 JSON，提示只写标准错误。`needs_auth`、`unsupported`、Claude 的 `waiting`/`expired` 作为状态放在 JSON 中，退出码为 0；账号不存在、禁用、路径错误、取消、超时、协议错误等整体失败退出码非 0。

Claude 示例（虚构数据）：

```json
{
  "schema_version": 1,
  "provider": "claude_code",
  "account_id": 1,
  "alias": "Claude 个人",
  "status": "ok",
  "source": "statusline_sample",
  "stale": false,
  "observed_at_unix": 1800000000,
  "refresh_seconds": 180,
  "expires_at_unix": 1800000360,
  "summary": {
    "limit_id": "seven_day",
    "duration_minutes": 10080,
    "reset_at_unix": 1800600000,
    "used_percent": "88",
    "remaining_percent": "12",
    "expired": false
  },
  "details": [
    {
      "limit_id": "five_hour",
      "duration_minutes": 300,
      "reset_at_unix": 1800003600,
      "used_percent": "63",
      "remaining_percent": "37",
      "expired": false
    },
    {
      "limit_id": "seven_day",
      "duration_minutes": 10080,
      "reset_at_unix": 1800600000,
      "used_percent": "88",
      "remaining_percent": "12",
      "expired": false
    }
  ]
}
```

Codex 示例（虚构数据，含积分单列）：

```json
{
  "schema_version": 1,
  "provider": "codex",
  "account_id": 2,
  "alias": "Codex 工作",
  "status": "ok",
  "source": "codex_app_server",
  "stale": false,
  "observed_at_unix": 1800000000,
  "refresh_seconds": 180,
  "expires_at_unix": 1800000360,
  "summary": {
    "limit_id": "codex",
    "duration_minutes": 10080,
    "reset_at_unix": 1800600000,
    "used_percent": "88",
    "remaining_percent": "12"
  },
  "details": [
    {
      "limit_id": "codex",
      "duration_minutes": 300,
      "reset_at_unix": 1800003600,
      "used_percent": "63",
      "remaining_percent": "37"
    },
    {
      "limit_id": "codex",
      "duration_minutes": 10080,
      "reset_at_unix": 1800600000,
      "used_percent": "88",
      "remaining_percent": "12"
    }
  ],
  "credits": [
    {
      "limit_id": "codex",
      "state": "available",
      "has_credits": true,
      "unlimited": false,
      "balance": "12.5"
    }
  ]
}
```

字段说明：

- `summary` 由 `agentmochi-core` 的 `Snapshot::tightest_window` 从有效剩余窗口中选最小者；全部未知时为 `null`。
- `details` 保留所有有效窗口；未知 `used_percent` 的窗口保留结构但 `remaining_percent` 为 `null`。
- `reset_at_unix`、`observed_at_unix`、`expires_at_unix` 均为 Unix 秒（UTC）。
- `credits` 只在 Codex 出现；`balance` 保持服务给出的十进制文本，不换算。

## 5. 限制与未覆盖

- 尚未用真实账号对账，见任务 2.7 和 2.8 与[核验表](providers.md)；本文全部为虚构样例，不计入实测覆盖。
- Claude Code 只能被动等待 statusLine 事件：没有新事件时显示 `waiting` 或 `expired`，不会主动请求额度、刷新时间戳或发起推理。`statusLine` 需要用户手动配置；本工具不修改 Claude Code 配置。
- Claude 样本每次有效事件整体替换窗口，因此一个只有 5 小时窗口的事件会让周窗口暂时显示未知，直到下一条包含周窗口的事件到达。
- Codex 需要本机已安装并已登录的官方客户端，且 app-server 协议与预期版本匹配；`apiKey` 登录不支持，需要重新登录的账号显示 `needs_auth`。本工具不猜测当前登录身份，账号归属由用户在确认时判断。
- 单次 `quota` 不读取登录文件或日志，不保存 Codex 路径、响应和用量历史。收到限流时会记录等待时间。已绑定自动监控的账号请用设置中的「立即刷新」。
- 离线测试使用模拟传输/模拟连接和临时目录，不启动真实 Codex 或 Claude Code，也不联网。

## 6. 离线验证

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

相关测试位于 `crates/agentmochi-adapters/tests`（解析与去重）、`crates/agentmochi-cli/tests/claude_quota.rs`（桥接白名单、部分更新、乱序、锁、等待/过期、只读）和 `crates/agentmochi-cli/tests/codex_quota.rs`（协议顺序、通知过滤、确认、路径限制、超时、错误脱敏、无持久化）。
