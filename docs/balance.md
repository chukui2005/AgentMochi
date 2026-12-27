# 单账号余额查询（0.0.3）

[图形界面接入指南](getting-started.zh-CN.md#连接服务) · [连接与授权](settings.md) · [服务核验表](providers.md)

以下是命令行和数据格式参考。日常添加账号和测试连接可直接在设置中完成。

[接口调研](provider-research.md) · [核验表](providers.md)

0.0.3 只做一件事：用户执行 `balance <id>`，在得知**服务与目标地址**并确认后，才解密该启用账号的本机 DPAPI 密钥，向固定的官方地址发起**一次** HTTPS GET。不轮询、不写历史、不做全量 `status`。

## 1. 命令

```powershell
agentmochi balance <账号 ID>
agentmochi balance <账号 ID> --account
```

- `--account` 只对 **OpenRouter** 有意义：默认查 Key 限额，加 `--account` 才查账户额度。两者独立，一方失败不会自动去查另一方。
- DeepSeek 与 Kimi 只有账户余额，传 `--account` 会被直接拒绝，不读取凭据也不发起请求。
- 其他六家服务在 0.0.3 返回“不支持”，同样不读取凭据、不发起请求。

在 Windows 仓库根目录运行以下示例。账号编号为虚构示例，已有配置请跳过初始化并使用自己的编号。确认查询会向服务商发送相应密钥。OpenRouter 账户查询可能需要额外权限，403 时保留原 Key 即可。

```powershell
# 1. 建立本地配置（%APPDATA%\AgentMochi\config.json）
cargo run -p agentmochi-cli -- config init

# 2. 按第 2 节把虚构账号写进 config.json，然后核对
cargo run -p agentmochi-cli -- config check

# 3. 在终端确认后输入密钥（隐藏输入，DPAPI 加密保存）
cargo run -p agentmochi-cli -- credential set 1

# 4. 查询余额：先提示服务与固定地址，再询问是否使用该账号凭据
cargo run -p agentmochi-cli -- balance 1

# 5. OpenRouter 账户额度（默认只查 Key 限额）
cargo run -p agentmochi-cli -- credential set 3
cargo run -p agentmochi-cli -- balance 3
cargo run -p agentmochi-cli -- balance 3 --account
```

## 2. 账号配置

`%APPDATA%\AgentMochi\config.json`（0.0.3 尚无 `add` 命令，账号条目需手动添加，见任务 2.11 与 6.1）：

```json
{
  "schema_version": 1,
  "refresh_seconds": 180,
  "accounts": [
    { "id": 1, "provider": "deepseek", "alias": "示例 DeepSeek", "enabled": true },
    { "id": 2, "provider": "kimi", "alias": "示例 Kimi", "enabled": true },
    { "id": 3, "provider": "openrouter", "alias": "示例 OpenRouter", "enabled": true }
  ]
}
```

`enabled` 为 `false` 的账号在 `balance` 中一律拒绝，且不读取凭据、不发起请求。

## 3. 固定请求目标

地址写在 `crates/agentmochi-adapters/src/endpoint.rs` 中，用户无法设置或覆盖，传输层还会再次核对地址是否在清单内。

| 服务 | 范围 | 方法与地址 |
|---|---|---|
| DeepSeek | 账户 | `GET https://api.deepseek.com/user/balance` |
| Kimi 开放平台 | 账户 | `GET https://api.moonshot.cn/v1/users/me/balance` |
| OpenRouter | Key（默认） | `GET https://openrouter.ai/api/v1/key` |
| OpenRouter | 账户（`--account`） | `GET https://openrouter.ai/api/v1/credits` |

传输约束（`crates/agentmochi-adapters/src/transport.rs`）：

- `reqwest` blocking + rustls，关闭默认 features，仅 HTTPS。
- 禁止重定向（`Policy::none()`），3xx 直接按状态报错，不携带凭据继续请求。
- 连接超时 5 秒，整体超时 15 秒。
- 响应体上限 64 KiB，超出即失败，不截断解析。
- 单次发送：显式 `.retry(reqwest::retry::never())`，不自动重试，失败也不切换到其他地址或范围。
- 授权头 `Bearer <key>` 标记为 sensitive；密钥在临时缓冲内拼装并清零。
- 非 200 只返回状态码，不读取响应体。

## 4. 确认与隐私

执行顺序固定：

1. 读取本地配置并定位账号；账号不存在或未启用时立即结束。
2. 校验服务与范围（含 `--account` 是否适用）。
3. 在标准错误输出**服务、范围与固定地址**，例如：
   `将查询 DeepSeek 的账户余额，固定地址 https://api.deepseek.com/user/balance`
4. 询问 `允许使用账号 #1 (示例 DeepSeek) 的本机 DPAPI 凭据发起上述查询？[y/N]`。
5. 仅在用户明确输入 `y` 后才解密凭据并发起一次请求。

取消、非交互（标准输入不是终端）或禁用时：**不打开凭据文件、不发请求**，退出码非零，错误文本为 `已取消，未访问凭据` 等固定文案。

输出只包含已知币种与安全字段：不打印密钥、请求头、响应正文或上游错误文本。上游状态只折算为类别（未授权、权限不足、限流、重定向、非预期状态码），业务失败只保留数值业务码。

## 5. 输出

成功时标准输出是一个 JSON 文档，诊断与提示只写标准错误；成功退出码 0，任何失败非 0。

```json
{
  "schema_version": 1,
  "provider": "deepseek",
  "account_id": 1,
  "alias": "示例 DeepSeek",
  "scope": "account",
  "status": "ok",
  "metrics": [
    {
      "kind": "balance",
      "currency": "CNY",
      "available": "110.00",
      "granted": "10.00",
      "topped_up": "100.00",
      "usable": true
    }
  ]
}
```

字段与语义：

- 金额一律是十进制字符串，保留服务给出的精度；不使用 `f64`，相减用 checked 运算。
- **缺值不补零**：服务没给或无法解析的金额保持 `null`（或省略），不会变成 `0`。
- `currency` 只可能是 `CNY` 或 `USD`；其他币种条目被丢弃，不影响同一响应里的有效币种。
- `kind` 取值：
  - `balance`：`available`（DeepSeek 为 `total_balance`，Kimi 为 `available_balance`）。DeepSeek 另带 `granted`/`topped_up`/`usable`，**赠金与充值金已含在总额内，不重复相加**（总额 110、赠金 10、充值 100 时显示 110）。Kimi 另带 `cash`（可为负）与 `voucher`，主值仍是官方给出的可用额。
  - `key_limit`：`limit_state` 为 `limited`（有上限）、`unlimited`（服务明确返回 `null`）或 `unknown`（字段缺失或不可解析，**不会当成无限**）；`used` 为已用额，未设上限时只显示已用额与 `limit_state`。`reset` 只接受 `daily`/`weekly`/`monthly` 或符合 UTC 时间戳格式的字符串，其余文本丢弃。
  - `credits`：`remaining = total − used`，可为负；任一缺失或溢出时为 `null`。
- `scope` 为 `key` 或 `account`，Key 限额不会被写成账户余额。

## 6. 错误类别

| 情形 | 用户可见信息 |
|---|---|
| 账号不存在 | `找不到该账号` |
| 账号未启用 | `账号未启用，未读取凭据，未发起请求` |
| 服务不支持 | `该服务暂不支持余额查询，未读取凭据，未发起请求` |
| 范围参数不适用 | `该服务只有账户余额，不需要 --account；未读取凭据，未发起请求` |
| 用户取消 / 非交互 | `已取消，未访问凭据` |
| 本机凭据无法解密 | `Windows 无法保护或解密此凭据，请在当前账号下重新输入` |
| 401 | `服务拒绝授权，请检查或重新输入密钥` |
| 403 | `当前密钥权限不足，无法读取该范围` |
| 429 | `请求过于频繁，请稍后重试`（测试中保留 `Retry-After` 秒数，不重试） |
| 3xx | `请求被重定向，已阻止且未继续携带凭据` |
| 其他状态码 | `服务返回非预期状态码 <code>` |
| 超时 / 网络 / 超长 / 非 UTF-8 | 固定分类文本 |
| 正文无法解析或没有可用数据 | `响应无法解析为预期的余额数据` / `响应没有可用的余额数据` |
| 业务失败 | `服务返回业务失败`（内部保留数值业务码，不转发 `message`） |

## 7. 离线验证

不联网、不使用真实密钥：

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

- `crates/agentmochi-adapters`：固定地址清单、授权头（Bearer + sensitive）、超时/限长边界、状态码映射、DeepSeek/Kimi/OpenRouter 的虚构响应解析（含赠金不重复计算、负现金、`limit: null` 与字段缺失的区别、科学计数法、28 位小数精度、`Decimal::MAX + 1` 溢出），以及 `tests/mock.rs` 的模拟传输集成测试。
- `crates/agentmochi-cli`：`tests/balance.rs` 用临时目录里的 DPAPI 凭据和模拟传输验证未知账号、禁用、取消、`--account` 适用范围、成功输出与错误脱敏；`tests/cli.rs` 验证二进制在非交互下拒绝。

## 8. 未覆盖

- 真实账号对账属于任务 2.14，需要在授权账号上与官方页面逐项核对，并记录到[核验表](providers.md)。本文件的样例全部为虚构数据，不计入覆盖数。
- 0.0.3 不包含轮询、历史写入、`status --json`、`providers`、`add-key`、`refresh`（见任务 2.11 与后续章节）。
- 其余六家服务的接入按任务 2.4 和 2.6–2.10 单独实现。
