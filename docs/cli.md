# 命令行：providers、add-key、refresh 与 status --json（0.0.5）

[图形界面接入指南](getting-started.zh-CN.md#连接服务) · [连接与授权](settings.md) · [服务核验表](providers.md)

以下是命令行和数据格式参考。日常添加账号和测试连接可直接在设置中完成。

v0.0.20 新增 [检查、下载与离线验签](releases/distribution.md)。`update check` 主动请求 GitHub，`update download <version> portable|installer` 仅下载本机已经核验的指定版本，`update verify <directory>` 离线验证同目录中的发布清单、签名及两个包。命令均不自动安装。

[余额查询](balance.md) · [额度读取](quota.md) · [本地数据](local-data.md) · [核验表](providers.md)

0.0.5 补齐四个本地命令，用于查看九家服务支持范围、为本机 DPAPI 保存 API Key、刷新余额/额度并读取统一状态。本文全部示例使用虚构账号与虚构数值，未使用真实账号对账；GLM 的实测记录待按[核验表](providers.md)补充。四个命令的离线验收见[审查记录](reviews/v0.0.5.md)。

首次使用可先运行 `agentmochi providers`。运行 `agentmochi config init` 后，在配置文件中只添加需要的账号，再运行 `agentmochi config check`。已有配置时请保留原账号和 ID。以示例中的 GLM 账号为例，依次运行 `agentmochi add-key 7`、`agentmochi refresh 7` 和 `agentmochi status --json`。

## 1. 配置与文件

配置位于 `%APPDATA%\AgentMochi\config.json`，结构如下。九家 `provider` 取值与 `providers` 命令输出一致；`enabled` 省略时默认禁用；`id` 必须是唯一正整数，不能复用旧 ID。

```json
{
  "schema_version": 1,
  "refresh_seconds": 180,
  "accounts": [
    { "id": 1, "provider": "claude_code", "alias": "Claude 个人", "enabled": true },
    { "id": 2, "provider": "codex", "alias": "Codex 工作", "enabled": true },
    { "id": 3, "provider": "cursor", "alias": "Cursor", "enabled": true },
    { "id": 4, "provider": "github_copilot", "alias": "Copilot", "enabled": true },
    { "id": 5, "provider": "deepseek", "alias": "DeepSeek", "enabled": true },
    { "id": 6, "provider": "kimi", "alias": "Kimi", "enabled": true },
    { "id": 7, "provider": "glm", "alias": "GLM Coding Plan", "enabled": true },
    { "id": 8, "provider": "siliconflow", "alias": "SiliconFlow", "enabled": true },
    { "id": 9, "provider": "openrouter", "alias": "OpenRouter", "enabled": true }
  ]
}
```

`%APPDATA%\AgentMochi` 下的本地文件：

| 文件 | 用途 |
|---|---|
| `config.json` | 版本、刷新间隔、账号 ID/服务/别名/启用状态。禁止写入密钥 |
| `config.json.bak` | 上一次配置，供 `config restore` 恢复 |
| `config.lock` | 配置写入锁 |
| `credentials\<账号 ID>.dpapi` | 当前 Windows 用户 DPAPI 密文，与服务、账号 ID 绑定 |
| `quota\claude\<账号 ID>.json` | Claude Code 最近一次白名单状态栏样本 |
| `quota\claude\<账号 ID>.lock` | Claude 样本写入锁 |
| `snapshots\<provider>\<账号 ID>.json` | `refresh` 写入的最新余额/GLM 快照（含安全失败状态） |
| `snapshots\<provider>\<账号 ID>.lock` | 该账号刷新全流程锁 |

v0.0.7 在最新快照之外增加本地 SQLite 历史。后台监控需要逐个账号单独授权。查询和保留规则见[后台采集与历史](monitor.md)。`status --json` 仍只读，不触发采集。

## 2. 命令总览

```powershell
$mochi = ".\target\release\agentmochi.exe"
& $mochi providers
& $mochi add-key 5
& $mochi refresh
& $mochi refresh 6
& $mochi refresh 2 --codex-exe "C:\Users\me\AppData\Local\Programs\codex\codex.exe"
& $mochi status --json
```

既有命令包括 `--version`、`--help`、`config init|check|restore|interval`、`credential set|check`、`balance`、`claude-bridge` 和 `quota`。凭据命令的适用范围见第 4 节。

## 3. `providers`

列出九家服务及支持范围，不读取本地配置，也不需要 `APPDATA`。输出为普通文本（不是 JSON）：

```text
AgentMochi 支持范围（九家，与本地配置无关）
claude_code     Claude Code           refresh：只重读本地样本；status：实时重读；add-key：不支持
codex           Codex                 自动监控：设置 → 连接与授权（codex.exe）；未绑定时 refresh：--codex-exe，确认后只查本次，不保存额度；status：读取监控快照，无快照时显示 waiting；add-key：不支持
cursor          Cursor                暂不支持个人剩余：官方仅提供团队 Admin API（团队用量/支出），不作为个人配额；无官方公开个人来源
github_copilot  GitHub Copilot        自动监控：设置 → 连接与授权（copilot-runtime.exe）；未绑定时 refresh：--copilot-runtime，确认后通过官方 SDK account.getQuota 查询；status：读取最新快照；add-key：不支持（使用本机 Copilot 登录）
deepseek        DeepSeek              refresh：账户余额；status：读取最新快照；add-key：支持
kimi            Kimi 开放平台          refresh：账户余额；status：读取最新快照；add-key：支持
glm             智谱 GLM Coding Plan   refresh：Coding Plan 额度（Authorization 原始 Key）；status：读取最新快照；add-key：支持
siliconflow     SiliconFlow 中国站     不可用：旧 /v1/user/info 已于 2026-08-14 停服，暂无可确认公开替代接口；不轮询旧路径
openrouter      OpenRouter            refresh：默认 Key 限额；status：读取最新快照；add-key：支持
```

## 4. `add-key <账号 ID>`

为已启用的四家 Key 服务账号（DeepSeek、Kimi、OpenRouter、智谱 GLM）交互确认后保存或替换本机 DPAPI 密文，复用 `credential set` 的确认与隐藏输入流程：

- 仅接受 `<账号 ID>` 一个参数；多传参数直接报用法错误，错误文本不回显参数内容。
- 密钥只在交互终端隐藏输入，禁止通过命令行参数、管道或重定向传入；非交互、管道输入或确认时回答非 `y` 都会取消，不创建 `credentials` 目录。
- 账号不存在、未启用或不是上述四家服务时直接拒绝，不读取或保存凭据。自 v0.0.30 起，`credential set` 和 `credential check` 也执行此检查。
- `add-key`、`credential set` 和设置页只接受 1 至 16,384 字节的可见 ASCII 密钥，不能含空格、换行或控制字符。旧密钥解密后也要通过相同校验。密文文件超过 64 KiB 时拒绝读取。
- 监控运行时请先撤销该账号的监控授权。若监控已因密钥失效暂停，可直接更新。写入前会复查账号及授权状态，拒绝写入时保留原凭据。更新后仍需重新授权才能恢复监控。
- 只保存当前 Windows 用户的 DPAPI 密文，不保存明文；解密失败时提示在当前账号下重新输入，不退回明文。
- 不联网。

## 5. `refresh [<账号 ID>] [--codex-exe <绝对路径> | --copilot-runtime <绝对路径>]`

默认刷新全部**启用**账号；给出 `<账号 ID>` 时只刷新该账号。禁用账号在默认模式被跳过；显式指定禁用账号返回 `disabled` 状态并计入失败。未知账号、非法参数、非 Codex 账号携带 `--codex-exe` 等直接报参数错误（退出码 1，不输出 JSON）。

### 5.1 各服务刷新方式

| 服务 | 刷新方式 |
|---|---|
| DeepSeek、Kimi | 交互确认后解密本机 DPAPI 凭据，各向固定官方地址发起一次账户余额请求；成功后写快照 |
| OpenRouter | 同上，默认只查 Key 限额（固定 `/api/v1/key`），不查账户额度；成功后写快照 |
| 智谱 GLM | 同上，向唯一固定地址 `https://open.bigmodel.cn/api/monitor/usage/quota/limit` 发起一次请求；该地址使用原始 Key 作为 `Authorization`（不加 `Bearer `），其余地址保持 `Bearer`；成功后写快照 |
| Claude Code | 只重读本地 statusLine 样本（`quota\claude\<ID>.json`），不联网、不读凭据、不写快照 |
| GitHub Copilot | 未绑定监控时提供 `--copilot-runtime <绝对 copilot-runtime.exe 路径>`，确认后通过官方 SDK `account.getQuota` 单次查询并保存快照。已绑定账号请在「连接与授权」中立即刷新，详见[说明](copilot.md)。 |
| Codex | 未绑定监控时提供 `--codex-exe <绝对 codex.exe 路径>` 并确认。单次启动 app-server，不保存路径与读数。已绑定账号在「连接与授权」中立即刷新。 |
| Cursor、SiliconFlow | 暂不支持，输出 `unsupported` 状态并在 `reason` 字段写明原因（Cursor 无官方个人剩余 API；SiliconFlow 中国站旧接口已停服），计入失败且不发起请求 |

### 5.2 授权与串行化

- 非交互终端不会联网、不会解密：确认回调在非终端输入时返回取消；取消不写任何快照。
- 四家 Key 服务统一处理：确认后获取按账号与服务的锁，在同一把锁内复查配置未变、解密凭据、发起一次固定请求并原子写回快照；写前再次复查配置未变。配置在确认后或请求期间变化时不会误发请求或丢弃迟到结果覆盖快照。
- 同一账号的并发 `refresh` 由账号锁串行化，慢的旧请求不会覆盖较新的结果；不同账号互不阻塞。
- 传输层复用既有固定清单、HTTPS 限制、禁止重定向、超时、64 KiB 响应上限与单次发送不重试；授权头标记为敏感并拒绝空值、空白、控制字节与其他非可见 ASCII，防止请求头注入。
- 所有诊断提示只写标准错误；上游响应正文、密钥、别名不会写入快照或错误文本。

### 5.3 智谱 GLM 字段白名单

请求固定为单次 `GET https://open.bigmodel.cn/api/monitor/usage/quota/limit`，响应示例（虚构）：

```json
{
  "code": 200,
  "success": true,
  "data": {
    "limits": [
      { "type": "TOKENS_LIMIT", "percentage": 30, "unit": 3, "number": 5, "nextResetTime": 1800000000000 },
      { "type": "TOKENS_LIMIT", "percentage": 70, "unit": 3, "number": 1, "nextResetTime": 1800003600000 },
      { "type": "TIME_LIMIT", "currentValue": 2, "usage": 100, "percentage": 2 }
    ]
  }
}
```

解析与输出规则：

- 只有 `code == 200` 且 `success == true` 才算成功；其他情况返回固定“业务失败”错误（最多带安全非 200 业务码），不输出上游消息或正文。
- 只保留白名单 `type`：`TOKENS_LIMIT` 输出 `kind: "tokens_limit"`，`TIME_LIMIT` 输出 `kind: "time_limit"`；未知类型跳过。
- `percentage` 保持服务原始值（仅接受 0–100，越界为 `null`）。方向尚未实测，**绝不推算剩余百分比、现金或金额**。
- `unit`、`number` 保留窗口原始值；`nextResetTime` 从毫秒转为 Unix 秒（负值或不可解析为 `null`）。
- `currentValue`、`usage` 仅对 `TIME_LIMIT` 读取，且只接受非负整数，分别映射为 `current_value`（当前调用次数）与 `total`（总次数）；`TOKENS_LIMIT` 的这两个字段恒为 `null`。
- 不同周期的同类条目各自独立按顺序保留，不按 `type` 合并百分比或重置时间。
- 单个字段损坏只令该字段为 `null`，其余有效字段保留；但只有 `unit`/`number`/`nextResetTime` 等元数据、没有任何有效用量（`percentage`、`current_value`、`total` 均为空）的条目不算成功，全部条目都无有效用量时返回“没有可用的额度数据”。

### 5.4 失败状态与退出码

Claude Code 的刷新只重读状态栏样本。读取操作成功仍可能返回 waiting 或 expired，脚本应同时检查账号状态与 stale。以下失败持久化规则适用于使用 Key 的四家服务。

- 确认后查询失败（含 HTTP 401、403、429、5xx、超时、业务失败、解析失败或本机凭据不可用）会保存安全失败状态：HTTP 401 记为 `needs_auth`，其余记为 `error`；同时保留上一次成功时间 `last_success_unix` 与旧指标，并把 `stale` 标为 `true`。没有旧成功值时 `last_success_unix` 为 `null`、指标为空数组。
- 用户取消确认不写快照，旧快照保持不变。
- 成功刷新会覆盖失败状态与旧指标，`stale` 恢复为 `false`。
- `refresh` 标准输出始终为单一 JSON（除非参数/配置错误）；退出码：
  - `0`：全部处理成功（Claude 的 `waiting`/`expired` 视为本地读取成功），或配置缺失/空列表；
  - `1`：全部失败或参数/配置错误；
  - `2`：部分失败，仍保留全部账号状态在 JSON 中。
- 配置缺失或没有启用账号时输出 `{"schema_version":1,"accounts":[]}` 到标准输出，并在标准错误提示可用 `agentmochi providers` 查看支持范围；配置文件损坏则报错（退出码 1，不输出 JSON）。

## 6. `status --json`

绝对只读：不联网、不读取凭据、不启动进程、不写配置/样本/快照、不获取写锁；只读配置、授权状态、Claude 样本和已有用量快照。只接受 `--json` 参数，读取成功退出码为 `0`。

| 服务 | `status --json` 数据来源 |
|---|---|
| Claude Code | 实时重读本地 statusLine 样本；状态为 `ok`、`expired`（超过两个刷新周期或窗口重置点已过）或 `waiting`（无样本） |
| Codex | 已授权时读取自动监控快照。未授权或无快照时显示 `waiting`。手动读数不进入该快照。 |
| DeepSeek、Kimi、OpenRouter、智谱 GLM | 读取 `refresh` 写入的按账号与服务隔离的最新快照 |
| GitHub Copilot | 读取已确认的单次查询或自动监控快照 |
| Cursor、SiliconFlow | `unsupported` |
| 禁用账号 | `disabled`，不读取样本或快照 |

- 快照状态为 `ok` 且 `now > last_success_unix + 2 * refresh_seconds` 时，`stale` 为 `true`。
- 快照状态为 `error` 或 `needs_auth` 时，`status` 保持该失败状态且 `stale` 恒为 `true`，继续显示旧成功时间与旧指标，直到下一次成功 `refresh` 恢复。
- 无快照的余额/GLM 账号显示 `waiting`。
- 损坏、跨服务、空成功或字段异常的快照文件被视为无有效快照（`waiting`），不会把异常值当作成功输出。

## 7. 输出 JSON

`refresh` 与 `status --json` 共用同一结构：

```json
{
  "schema_version": 1,
  "accounts": [
    {
      "account_id": 6,
      "alias": "Kimi",
      "provider": "kimi",
      "status": "ok",
      "stale": false,
      "last_success_unix": 1800000000,
      "metrics": [
        { "kind": "balance", "currency": "CNY", "available": "10", "cash": "-2", "voucher": "10" }
      ]
    }
  ]
}
```

- 顶层字段：`schema_version`（当前为 1）、`accounts`（按配置顺序）。
- 账号字段：`account_id`、`alias`、`provider`、`status`、`stale`、`last_success_unix`（Unix 秒 UTC，未知为 `null`）、`metrics`（带单位的指标数组，未知值为 `null`）。
- `status` 取值：`ok`、`waiting`、`expired`、`needs_auth`、`error`、`cancelled`、`unsupported`、`disabled`。

指标类型与单位：

| `kind` | 来源 | 主要字段与单位 |
|---|---|---|
| `balance` | DeepSeek、Kimi | `currency`（CNY/USD）、`available`、`granted`、`topped_up`、`usable`、`cash`、`voucher`；金额为十进制字符串，未知金额不补零，服务专有的可选明细可能省略 |
| `key_limit` | OpenRouter | `currency`（USD）、`limit_state`、`limit`、`remaining`、`used`、`reset`（周期关键字或 UTC 时间戳） |
| `credits` | OpenRouter 账户额度（仅 `balance --account`） | `currency`（USD）、`total`、`used`、`remaining` |
| `tokens_limit` / `time_limit` | 智谱 GLM | `percentage`（原始 0–100）、`unit`、`number`、`reset_at_unix`、`current_value`、`total`；未知为 `null` |
| `quota` | Claude Code（及 Codex 刷新输出） | `limit_id`、`duration_minutes`、`reset_at_unix`、`used_percent`、`remaining_percent`、`expired` |
| `codex_credits` | Codex 刷新输出 | `limit_id`、`state`、`has_credits`、`unlimited`、`balance` |
| `copilot_quota` | GitHub Copilot（`refresh --copilot-runtime` 快照） | `quota_type`、`entitlement_requests`（`-1` 为无限量）、`used_requests`、`remaining_percentage`（直接采用 SDK 值）、`reset_at_unix`、`unlimited`；缺失为 `null` |

示例：GLM 快照（虚构数据，多周期独立保留，未推算剩余）：

```json
{
  "kind": "tokens_limit",
  "percentage": "30",
  "unit": 3,
  "number": 5,
  "reset_at_unix": 1800000000,
  "current_value": null,
  "total": null
}
```

## 8. 快照存储与安全

`snapshots\<provider>\<账号 ID>.json` 只保存类型化安全字段（虚构示例）：

```json
{
  "schema_version": 1,
  "provider": "kimi",
  "account_id": 6,
  "status": "ok",
  "last_success_unix": 1800000000,
  "last_attempt_unix": 1800000000,
  "metrics": [
    { "kind": "balance", "currency": "CNY", "available": "10", "cash": "-2", "voucher": "10" }
  ]
}
```

- 不保存别名、密钥原文、请求头、上游正文或任何未知字段；文件大小上限 64 KiB，指标数量上限 32。
- 读写都做严格校验：`provider` 与目录/字段一致；DeepSeek/Kimi 只允许 `balance`，OpenRouter 默认只允许 `USD` 的 `key_limit`，GLM 只允许 `tokens_limit`/`time_limit`；拒绝空成功、跨服务指标、越界百分比、负重置时间、非法 `limit_id`、未知顶层字段与超限指标数量（不截断、不静默丢弃）。
- OpenRouter 的 `reset` 复用解析层 `safe_reset` 白名单校验（`daily`/`weekly`/`monthly` 或严格 UTC 时间戳），任意文本一律拒绝。
- 写入使用账号锁与同目录临时文件原子替换；读取只打开文件，不创建目录或锁文件。

## 9. 限制与未覆盖

- 任务 2.6 与 2.11 的授权真实账号对账尚未完成，本文与测试全部使用虚构数据，不计入实测覆盖；请在[核验表](providers.md)补充证据与限制。
- 智谱 GLM 的 `percentage` 方向（已用还是剩余）尚未实测，只显示原始值，不推算剩余、现金或金额；`unit`、`number` 保持原始值，不换算为分钟或次数。
- `refresh` 对 OpenRouter 只查默认 Key 限额，不查询账户额度；需要账户额度时仍使用 `balance <ID> --account`。
- Codex 和 GitHub Copilot 的持续授权通过[连接与授权](monitor.md#codex-与-github-copilot)设置。可用 `monitor list` 查看，用 `monitor disable <id>` 撤销。
- Claude Code 依赖用户手动配置 statusLine 桥接，工具不修改第三方配置；无新事件时显示 `waiting` 或 `expired`。
- Cursor 和 SiliconFlow 中国站没有已接入的个人余量查询来源，详见[核验表](providers.md)。
- 不读取、不写回、不代刷新任何第三方登录状态；密钥只以当前 Windows 用户 DPAPI 密文保存。

## 10. 离线验证

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
```

相关测试：

- `crates/agentmochi-adapters/tests/glm.rs` 与 `src/glm.rs`：GLM 固定地址、原始 Key 头、业务失败、白名单字段、多周期独立、无有效用量拒绝与脱敏。
- `crates/agentmochi-adapters/src/transport.rs`：仅 GLM 原始授权、其他地址 Bearer、敏感头与注入拒绝。
- `crates/agentmochi-cli/tests/refresh_status.rs`：刷新成功→失败→`status`→恢复、401 `needs_auth`、取消不写、配置变动不误发、锁串行化、缓存严格校验、Codex 单次读数不缓存、Claude 实时重读、只读 `status`。
- `crates/agentmochi-cli/tests/cli_commands.rs`：`providers` 九家、`add-key` 拒绝规则、空/损坏配置、退出码 0/1/2、标准输出单一 JSON 与诊断仅写标准错误。

## 11. 任务栏模式与活跃检测（v0.0.13）

任务栏偏好仍保存在独立的 `%APPDATA%\AgentMochi\summary.json`，不联网、不读取凭据。`summary` 命令在 v0.0.8 的 `show`、`hide`、`slots`、`pins`、`urgent` 基础上增加：

```powershell
agentmochi summary mode smart|quiet|fixed|dots|carousel|active
agentmochi summary fixed deepseek kimi glm openrouter   # 2–4 家；不带参数清空
agentmochi summary carousel pinned|all
agentmochi summary carousel interval 10                # 3–60 秒，默认 10
agentmochi summary active-window 180                    # 1–86400 秒，默认 180
agentmochi summary activity authorize deepseek "C:\fictional\deepseek.log"
agentmochi summary activity status [--json]
agentmochi summary activity revoke deepseek
```

- `fixed` 独立保存 2–4 家服务和顺序，不占用两家置顶上限；`pins` 仍最多两家。切换模式不清空置顶、固定选择或账号授权。
- 轮播默认仅选置顶的正常服务，`carousel all` 才包含全部正常服务；间隔只接受 3–60 秒，拒绝 2 或 61 等越界值并保留上次设置。
- 活跃检测日志授权只接受已存在本地文件的绝对路径；只读取文件元数据（修改时间），禁止读取正文、扫描目录或读取命令行/会话。撤销授权或禁用账号会立即清除相应活跃状态。
- 日志路径与授权保存在 `activity_sources.json`，活跃状态保存在 `activity_state.json`（只含服务/账号/指标键与时间，不含路径），两者均不进入 `settings export`、设置 JSON 或诊断日志。状态损坏时安全降级为无活跃来源，不覆盖损坏文件。
- `settings set` 同步支持 `summary-mode`、`fixed`、`carousel`/`carousel-scope`、`carousel-interval`、`active-window`；`settings show --json` 与导入导出包含对应摘要偏好字段，旧导出缺字段时按智能模式与默认值导入。
- 相关离线测试：`crates/agentmochi-core/src/activity.rs`、`crates/agentmochi-core/tests/summary.rs`、`crates/agentmochi-cli/tests/summary_modes_activity.rs`。真实桌面点击、拖动、缩放与日志文件权限仍按[交接报告](agent/handoff-v0.0.13.md)复验。
