# 九家服务如何接入麻薯

2026-12-16 桌面调研 · [产品需求](README.md) · [实测核验表](providers.md)

**先做 DeepSeek 和 Kimi 的余额查询，用 Codex 验证订阅窗口，再用 Claude Code 验证事件更新。** 前两家有明确的余额字段，后两家可以验证“当前剩余”和“上次观察到的剩余”在界面上是否容易区分。

本文记录官方资料和指定版本的公开源码。没有调用真实账号、读取本机凭据或验证 Windows 运行环境。下文的先后顺序是建议，原定九家名单和稳定版门槛保持不变。

## 1. 接入决策表

| 服务 | 优先验证的来源 | 可以回答的问题 | 主要限制 |
|---|---|---|---|
| DeepSeek | 公开余额 API | 各币种还能用多少钱 | 赠金已包含在总额内 |
| Kimi | 公开余额 API | 国内开放平台可用金额 | 现金可为负，不能自行相加 |
| OpenRouter | Key API 和账户 Credits API | 此 Key 还能用多少、账户还剩多少 | 两种权限和范围独立 |
| Codex | 官方 App Server 协议 | 当前账号各周期剩余和积分 | 需要匹配客户端版本及登录类型 |
| Claude Code | 官方 statusLine 事件 | 最近一次响应后的窗口额度 | 无新事件时无法保证实时 |
| GitHub Copilot | 官方 SDK 账户配额 | 当前权益剩余与重置 | 依赖 CLI 运行时，计费报告口径不同 |
| 智谱 GLM | 官方个人版插件源码 | Coding Plan 配额 | 窗口及百分比方向待对账 |
| Cursor | 团队 Admin API 已有文档 | 团队用量和支出 | 个人剩余额度仍缺公开契约 |
| SiliconFlow 中国站 | 旧接口已停服 | 暂只能指引到控制台核对 | 未确认新的公开余额 API |

## 2. 三家可直接验证的 HTTP 接口

### DeepSeek

[官方余额文档](https://api-docs.deepseek.com/zh-cn/api/get-user-balance/) · [CodexBar 解析器](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Sources/CodexBarCore/Providers/DeepSeek/DeepSeekUsageFetcher.swift)

使用用户提供的 API Key 进行 Bearer 认证，调用 `GET https://api.deepseek.com/user/balance`。遍历 `balance_infos[]`，将字符串金额按十进制读取。主值取 `total_balance`，明细取 `granted_balance`、`topped_up_balance`，可调用状态单独保留 `is_available`。

CodexBar 在多个余额中优先选择正数美元余额作为摘要。麻薯建议让用户选择摘要币种，其余币种留在明细。若一项不可解析，不影响其他币种。例：总额 110，赠金 10，充值 100，显示 110。

### Kimi 开放平台

[官方余额文档](https://platform.kimi.com/docs/api/balance) · [CodexBar](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Sources/CodexBarCore/Resources/Plugins/moonshot.ts#L18-L60) · [all-api-hub](https://github.com/qixing-jk/all-api-hub/blob/796d3b61e9e168f5b0f4b4a96313d059d0df9ff4/src/services/apiService/kimiOpenPlatform/balance.ts#L47-L74)

国内站使用对应 API Key 进行 Bearer 认证，调用 `GET https://api.moonshot.cn/v1/users/me/balance`。检查业务状态后读取 `data.available_balance`，单位为元。现金和券分别为 `cash_balance` 与 `voucher_balance`。国内与国际站密钥独立，禁止自动换域重试。

all-api-hub 按网页和开放接口分别处理金额。麻薯只采用官方接口给出的可用额。若现金为 −2，券为 10，服务返回可用 10，主值仍为 10。现金欠费另行标注。Kimi Code 订阅不在该结果内。

### OpenRouter

[官方限额说明](https://openrouter.ai/docs/api/reference/limits) · [账户接口参考](https://openrouter.ai/docs/api/api-reference/credits/get-remaining-credits) · [CodexBar 双查询](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Sources/CodexBarCore/Resources/Plugins/openrouter.js#L58-L100)

| 目标 | Bearer 凭据与请求 | 解析与降级 |
|---|---|---|
| Key 范围 | 普通 Key，GET https://openrouter.ai/api/v1/key | 读取 data.limit、limit_remaining、limit_reset、usage。上限为空时只显示已用及未设 Key 上限 |
| 账户范围 | 另行授权，GET https://openrouter.ai/api/v1/credits | 在 data 内算 total_credits − total_usage，保留负数。403 标记账户权限不足，不抹去 Key 数据 |

两份官方文档的权限描述详略不同。账户接口参考要求管理密钥，限额说明还列出组织管理员或所有者创建的个人密钥，并排除工作区级管理密钥。首版从普通 Key 开始，不强制索取管理权限。实测按密钥类别记录结果。若账户剩 75 美元、Key 剩 4 美元，显示两行，不能把 4 标成账户余额。

## 3. 三种通过本地客户端获得配额的方式

### Codex

[官方 App Server 说明](https://developers.openai.com/codex/app-server/) · [协议方法](https://github.com/openai/codex/blob/58c431d48970ad6c3cbfba8098be01933634bbf7/codex-rs/app-server-protocol/schema/typescript/ClientRequest.ts) · [响应结构](https://github.com/openai/codex/blob/58c431d48970ad6c3cbfba8098be01933634bbf7/codex-rs/app-server-protocol/schema/typescript/v2/GetAccountRateLimitsResponse.ts) · [快照](https://github.com/openai/codex/blob/58c431d48970ad6c3cbfba8098be01933634bbf7/codex-rs/app-server-protocol/schema/typescript/v2/RateLimitSnapshot.ts) · [窗口](https://github.com/openai/codex/blob/58c431d48970ad6c3cbfba8098be01933634bbf7/codex-rs/app-server-protocol/schema/typescript/v2/RateLimitWindow.ts)

优先验证已登录的本地 Codex App Server。初始化后请求 `account/rateLimits/read`，解析 `rateLimits` 和可选的 `rateLimitsByLimitId`。保留限额 ID 和模型范围，主次窗口分别读取 `usedPercent`、`windowDurationMins`、`resetsAt`。同一限制的默认快照和映射项去重。积分单列，不按固定汇率换算。

[Windows 开源实现](https://github.com/CodeZeno/Claude-Code-Usage-Monitor/blob/24f67e6174534b07a9605bade2075acf9c4fbec7/src/poller/codex.rs#L13-L60)直接调用网页后端。麻薯优先让官方客户端处理登录。需测未安装、未登录、API Key 登录、不同版本、只有单窗口和多模型限制。不要为了获取限额扫描对话日志。

### Claude Code

[官方状态栏字段与更新条件](https://code.claude.com/docs/en/statusline) · [Windows 开源实现](https://github.com/CodeZeno/Claude-Code-Usage-Monitor/blob/24f67e6174534b07a9605bade2075acf9c4fbec7/src/poller/claude.rs#L19)

官方 statusLine 为符合条件的订阅提供 `rate_limits.five_hour`、`seven_day`，读取 `used_percentage` 和 Unix 秒 `resets_at`。上下文占用 `context_window` 必须排除。首次 API 响应前可能没有数据，两个窗口都可独立缺省。

建议提供用户主动配置的本地桥接，只转交额度字段和采样时间，保留已有状态栏输出。避免照搬开源项目的 OAuth 后端调用。无数据时显示“等待 Claude Code 返回额度”。刷新只能重读最近样本，不能更新时间戳或主动发起消耗额度的推理。过期后显示上次记录并暂停预测。

### GitHub Copilot

[官方 SDK 配额](https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/usage-and-billing) · [账单 REST API](https://docs.github.com/en/rest/billing/usage) · [官方核对入口](https://docs.github.com/en/copilot/how-tos/manage-and-track-spending/monitor-ai-usage)

优先验证本地 SDK 的 `account.getQuota`，按运行时返回的 `quotaSnapshots` 键识别权益。直接使用 `remainingPercentage`，不要再次取反。记录 `resetDate`；`entitlementRequests = -1` 表示无限。缺少某项时给出实际支持范围。

个人账单的 `GET /users/{username}/settings/billing/ai_credit/usage` 使用 Plan 读取权限，提供期间消费报告。只有报告时不能推断实时剩余额度。[Windows 开源实现](https://github.com/CodeZeno/Claude-Code-Usage-Monitor/blob/24f67e6174534b07a9605bade2075acf9c4fbec7/src/poller/copilot.rs#L15-L30)使用内部用户接口，适合作为旧字段样例。验收要与相同套餐的 IDE 或账户页对照，记录 SDK 和 CLI 版本。

## 4. 需要单独验证的来源

### 智谱 GLM

[官方个人版用量插件](https://docs.bigmodel.cn/cn/coding-plan/extension/usage-query-plugin) · [官方查询脚本](https://github.com/zai-org/zai-coding-plugins/blob/0446d0bb0bc537d97d3ab3664c4b8b9c4a0e1254/plugins/glm-plan-usage/skills/usage-query-skill/scripts/query-usage.mjs#L38-L155)

官方插件针对个人版 Coding Plan。脚本根据服务区域选域，在国内站请求 `GET https://open.bigmodel.cn/api/monitor/usage/quota/limit`，授权头按该脚本的约定处理。脚本区分 TOKENS_LIMIT 和 TIME_LIMIT。源码证明插件使用过这条路径，尚不能证明存在长期稳定的公共 REST 契约。

先对比同一周期消费前后的插件结果和官方页面，确认 percentage 的方向、时间单位、窗口与重置字段。未确认前不做阈值告警。不得把工具调用数、套餐用量或积分折成现金余额。

### Cursor

[官方团队 Admin API](https://cursor.com/docs/account/teams/admin-api) · [Windows 开源实现](https://github.com/CodeZeno/Claude-Code-Usage-Monitor/blob/24f67e6174534b07a9605bade2075acf9c4fbec7/src/poller/cursor.rs#L268-L370)

官方团队接口提供成员用量与支出，如 `POST /teams/daily-usage-data`。这份文档不能证明普通个人套餐拥有等价的余额 API。开源客户端优先查询当前计费周期，失败再尝试 usage-summary。这两条产品内部路径需单独评估，不能用团队消费报表冒充个人配额。

先按个人版与团队版分别核验。若只有费用，则显示账期和费用，额度未知。没有可授权的个人来源时保留控制台入口，不自动提取浏览器会话，也不计为个人配额通过。

### SiliconFlow 中国站

[官方停服公告](https://docs.siliconflow.cn/docs/release-notes/overview?release=api-service-adjustment-userinfo-endpoint-deprecation) · [CodexBar 接入说明](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/docs/siliconflow.md#L18-L52) · [停服处理](https://github.com/steipete/CodexBar/blob/1a9a8cba8b445d351b10a263bbe7317e8b0cd486/Sources/CodexBarCore/Resources/Plugins/siliconflow.ts#L23-L57)

中国站原 `/v1/user/info` 余额路径已于 **2026-08-14** 停服。公告提到后续替代方案，本次没有找到可确认上线的中国站公开替代接口。CodexBar 将中国站网页查询与国际站 API 区分开，旧接口失败时报告不可用。

建议在麻薯中停止轮询旧路径，显示“当前来源不可用”和[中国站控制台](https://cloud.siliconflow.cn/)入口。国际站不能替代中国站验收。若后续考虑网页查询，需要另行验证授权方式、返回单位和稳定性。仅能跳转控制台不计入通过。

## 5. 中转站和跨来源设计

[all-api-hub 的 New API 单位处理](https://github.com/qixing-jk/all-api-hub/blob/796d3b61e9e168f5b0f4b4a96313d059d0df9ff4/src/services/apiService/newApiFamily/quotaAsset.ts#L8-L40)按站点保留原始 quota，并明确区分标准折算与未知部署。[Sub2API 账号实现](https://github.com/qixing-jk/all-api-hub/blob/796d3b61e9e168f5b0f4b4a96313d059d0df9ff4/src/services/apiService/sub2api/account/accountData.ts#L220-L275)将用户身份和钱包余额关联。两者不能共用一个固定换算常数。

- 每个站点记录来源、授权范围、计量单位与折算依据。无法证明兑换比例时显示原始 quota。
- 仅有模型调用 Key 时，不假定它具有用户钱包读取权限。One API 仍需另查对应部署版本。
- 为快照补充来源种类、观察时间、可否主动刷新、权限状态。允许账户余额不可见而 Key 限额仍有效。
- 本地 CLI 或 SDK 为可选依赖，需分别测量其子进程内存、退出行为和启动延迟。公开性能报告同时列出麻薯自身和包含辅助进程的占用。

## 6. 建议的首轮验证

1. 用 DeepSeek、Kimi 的官方样例验证金额、币种和负现金，再以授权账号对账。
2. 在同一台 Windows 机器验证 Codex 主动读取与 Claude Code 被动事件。断开客户端后确认旧样本不被刷新成新数据。
3. 用普通 Key 验证 OpenRouter 权限不足时的部分成功。分别核对 Copilot SDK 和 GLM 插件，记录版本与周期差异。
4. 提前调查 Cursor 个人来源和 SiliconFlow 中国站替代方案。任一家没有可信来源时，继续以预览版发布，保留稳定版九家实测要求。

所有 GitHub 源码链接均固定到本次查看的提交。引用用于对照行为，未引入第三方代码。

## 7. 2026-12-18 接入前复核

以下为 v0.0.11 开发时重新核对官方公开资料的记录。未调用真实账号，未读取本机凭据或会话；开源实现只作字段对照。

### GitHub Copilot（任务 2.10）

- 官方文档：[Usage and billing metrics · Copilot SDK](https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/usage-and-billing)（2026-12-18 查阅）；[Copilot SDK quickstart](https://docs.github.com/en/copilot/get-started/sdk-quickstart)（2026-12-18 查阅）；[Microsoft Copilot SDK README](https://github.com/microsoft/copilot-sdk) 与 [Rust SDK README](https://github.com/microsoft/copilot-sdk/blob/main/rust/README.md)（2026-12-18 查阅）；[默认随附运行时](https://github.com/microsoft/copilot-sdk/blob/main/docs/setup/bundled-cli.md) 与 [使用自己的 runtime 二进制](https://github.com/microsoft/copilot-sdk/blob/main/docs/setup/local-cli.md)（2026-12-18 查阅）。
- 适用范围与认证：官方 SDK 提供 `account.getQuota`（Server RPC），使用当前 Copilot CLI/Runtime 登录（或环境变量/OAuth/BYOK，由 SDK 处理）；AgentMochi 不读取、不保存 GitHub 凭据。字段：`quotaSnapshots` 按运行时配额键（常见 `premium_interactions`、`chat`、`completions`）返回，`entitlementRequests`（`-1` 表示无限量）、`usedRequests`、`remainingPercentage`（直接为剩余百分比，不取反）、`resetDate`（ISO 8601，官方文档说明为配额重置日期）、`isUnlimitedEntitlement` 等。缺失值保持未知，零次与缺值分开。
- 运行时要求：官方 Rust SDK 版本 `copilot-sdk 2.0.16-preview.5`（MIT，`rust-version = 1.94.0`）；默认 `bundled-in-process` 在构建时下载/内嵌原生 Runtime。本仓库为避免构建期网络下载与体积膨胀，使用 `default-features = false, features = ["runtime"]`，并在 `.cargo/config.toml` 设置 `COPILOT_SKIP_CLI_DOWNLOAD=1`；用户通过 `--copilot-runtime <绝对 copilot-runtime.exe>` 显式提供来自官方 `github/copilot-cli` 发布包的兼容 Runtime，与现有 `--codex-exe` 的本地显式路径边界一致。该方式要求用户确保 SDK 与 runtime 版本兼容。
- 未覆盖：未用真实 Copilot 账号对账；SDK 的 `account.getQuota` 与 `resetDate` 仍标注为实验性线协议，官方 issue 提到 `resetDate` 可能返回请求时间戳，需真实账号验证；初版仅提供显式终端刷新。自 v0.0.23 起可通过[设置](monitor.md#codex-与-github-copilot)单独授权后台监控；429/超时等由 SDK 错误类别映射，无法区分 SDK 内部 HTTP 细节时按不可用/退避处理。

### Cursor（任务 2.9）

- 官方文档：[Cursor Admin API](https://cursor.com/docs/account/teams/admin-api)（2026-12-18 查阅；当前文档还出现在 `docs.grok.com/build/agents-window/account/teams/admin-api` 的官方重定向）。仅记录团队管理接口 `POST /teams/spend`、`POST /teams/daily-usage-data`、`POST /teams/filtered-usage-events`，使用 Team Admin API Key 的 Basic 认证，面向 Team/Enterprise 管理员，返回团队成员工时、成员支出（`spendCents`/`overallSpendCents`）和用量，不返回个人套餐剩余额度。
- 个人来源：[Cursor 社区官方回复（2026-05-19 / 2026-07-08）](https://forum.cursor.com/t/usage-api-cli-command/160967) 明确说明个人 Pro 套餐没有公开用量 API 或 CLI 命令，程序化数据仅 Admin API / Analytics API 团队功能；[Models & Pricing](https://cursor.com/docs/models-and-pricing)（2026-12-18 查阅）描述套餐包含用量与按需消费，但未提供个人剩余查询契约。第三方 `GET cursor.com/api/usage-summary` / Connect RPC 属于未公开逆向接口，不作为可信来源。
- 结论：保持 `unsupported`，原因写入 `providers`、`status --json` 的 `reason` 与面板明细；团队管理数据不得冒充个人剩余，不抓取浏览器会话，不提供控制台跳转充当接入。下一步需等待官方个人额度 API，或在独立评审后增加仅标注团队用量的独立范围。

### SiliconFlow 中国站（任务 2.4）

- 官方公告：[SiliconFlow 更新公告 · /user/info 接口停止服务（2026-08-11）](https://docs.siliconflow.cn/docs/release-notes/overview?release=api-service-adjustment-userinfo-endpoint-deprecation)（2026-12-18 查阅）：`/user/info` 已于 **2026-08-14** 停止服务，公告称“后续平台将适时提供账户层面的替代 API，上线后另行通知”。
- 复核：同一[更新公告页](https://docs.siliconflow.cn/docs/release-notes/overview)截至 2026-12-18 的最新条目（2026-12-10 账户安全公告）未发布账户余额替代 API；中国站 API 手册列表包含对话、嵌入、重排、图像、语音、视频、文件、批处理、模型列表等接口，未列出余额/用户信息接口。国际站 `api.siliconflow.com` 不能替代中国站验收。
- 结论：保持 `unsupported` 并附明确停服原因；不轮询旧路径、不抓取浏览器会话、不以控制台链接冒充接入。下一步等待官方公告替代 API 并完成脱敏样例与真实账号对账。
