# 九家服务接入与核验表

[文档目录](README.md) · [官网与开源实现对照](provider-research.md) · [原始简报 §4.1](agentmochi-requirements.md)

## v0.1.4 支持范围

2026-12-28 复核。**九家中有七家可以查询或读取本地样本，只有两家完成过真实账号对账。** 两份对账记录来自 [v0.0.24](reviews/v0.0.24.md)。本轮对照官方说明、代码和[离线回归](reviews/v0.0.29.md)，未追加任何真实账号请求。操作见[连接服务](getting-started.zh-CN.md#连接服务)。

| 服务与来源 | 本版本能读什么 | 授权与失败处理 | 证据 |
| --- | --- | --- | --- |
| [Codex](https://developers.openai.com/codex/app-server/) | 本机 app-server 的 `account/rateLimits/read` 或 [OAuth](monitor.md#codex-oauth) 只读查询，窗口与积分分列 | 用 ChatGPT 登录，核对程序或文件登录来源。同一 Store 安装[核验升级后继续监控](monitor.md#codex-与-github-copilot)。换账号或来源须重新授权 | 本机程序已实测单窗口及积分，OAuth 仅离线验证 |
| [DeepSeek](https://api-docs.deepseek.com/zh-cn/api/get-user-balance/) | `/user/balance` 按币种取总额，单列 API 可用性 | 保存 API Key。若缺总额请重试，赠金、充值金不再累加。不能从单一币种推断全部耗尽 | 实测，限当时返回的单一币种 |
| [Claude Code](https://code.claude.com/docs/en/statusline) | 用户主动转发状态栏的 5 小时、7 天样本，已用比例换算剩余 | 按账号合并桥接配置。无样本或样本过期时检查状态栏，等待下一次事件，重复读取不延长有效期 | 离线验证 |
| [GitHub Copilot](https://docs.github.com/en/copilot/how-tos/copilot-sdk/features/usage-and-billing) | SDK `account.getQuota` 返回的请求数、比例或无限量 | 登录后核对 copilot-runtime.exe。空快照检查套餐和运行时版本，不把缺失当成零次 | 离线验证 |
| [Kimi](https://platform.kimi.com/docs/api/balance) | 国内站 `api.moonshot.cn` 返回的可用余额，已含代金券 | 使用国内站 API Key。拒绝授权时先检查站点。缺少 available_balance 时不以现金或代金券代替 | 离线验证，未覆盖 Kimi Code 订阅 |
| [智谱 GLM](https://docs.bigmodel.cn/cn/coding-plan/extension/usage-query-plugin) | 中国站个人 Coding Plan，通过[用量插件对应接口](https://github.com/zai-org/zai-coding-plugins/blob/0446d0bb0bc537d97d3ab3664c4b8b9c4a0e1254/plugins/glm-plan-usage/skills/usage-query-skill/scripts/query-usage.mjs#L38-L155)读取 | 使用对应套餐密钥。业务拒绝时检查套餐和权限。百分比方向及周期待对账，暂不推算剩余 | 离线验证 |
| [OpenRouter](https://openrouter.ai/docs/api/reference/limits) | 默认 `/key` 仅取当前密钥限额和用量。未设上限时丢弃占位剩余值 | 保存 API Key。[账户点数](https://openrouter.ai/docs/api/api-reference/credits/get-remaining-credits)须通过 CLI 单独授权，组织账号需相应权限。403 先查权限，不切换查询范围 | 离线验证 |
| [Cursor](https://cursor.com/docs/account/teams/admin-api) | 仅本地记录。团队成员支出不足以确定个人配额 | 不索取密钥，不启动查询。等待可核验的个人剩余来源 | 接入受阻 |
| [SiliconFlow 中国站](https://docs.siliconflow.cn/docs/release-notes/overview?release=api-service-adjustment-userinfo-endpoint-deprecation) | 仅本地记录。旧 `/user/info` 已停用 | 不索取密钥，不请求旧地址。尚未确认公开替代接口 | 接入受阻 |

### 暂停后如何恢复

在「设置 → 连接与授权」中，密钥服务遇到 401 后暂停，授权记录保留。点「更新密钥」替换同一账号的密钥，保存本身只写本机。可先「授权查询一次」，核对成功后再点「重新授权」。监控正常运行时需先撤销授权才能换密钥。限流时请等到重试时间，重新授权不会跳过等待。详情与托盘刷新只提示错误类别。

### 发布门槛评估

[中转站](releases/v0.0.17.md)、[导入日报](releases/v0.0.19.md)和仅本地账号均不计入实测。v0.1.4 正式版沿用已有 **2/9** 的实测记录。其他服务由具备对应套餐和环境的参与者继续核对。反馈请写明客户端版本、站点、套餐、读数单位和核对时间，隐去账号标识、密钥与登录信息。两家仅能本地记录的服务仍缺少合适的数据源。见[验收记录](acceptance.md)。

<a id="verify-providers"></a>

## 帮忙核对其他服务

请在 Windows x64 上打开 [AgentMochi v0.1.4](https://github.com/chukui2005/AgentMochi/releases/tag/v0.1.4)，只选一个你正在用的服务。按[连接说明](getting-started.zh-CN.md#连接服务)授权。核对一次读数就有帮助，无需为测试消费额度或打开自动刷新。

1. 同时打开服务商用量页或官方工具，确认是同一账号、站点和套餐。记录核对时间与时区。
2. 在 AgentMochi 打开对应账号，获取一次新读数。Claude Code 需等下一次状态栏更新。确认两边单位、统计周期和“已用／剩余”方向一致。
3. 如果期间有新的消耗或窗口重置，请换个时间再对照。没有数据时请记录页面提示，保留“未知”和“零”的区别。

| 服务 | 这次想核对什么 |
| --- | --- |
| Claude Code | 5 小时和 7 天窗口分开比较，确认剩余百分比和重置时间 |
| GitHub Copilot | 套餐额度、剩余请求数及重置日期，特别留意无限量与剩余零次的区别 |
| Kimi | 国内 API 平台的可用余额与币种，含代金券。Kimi Code 订阅另计 |
| 智谱 GLM | 中国站个人 Coding Plan 的百分比方向、周期和重置时间 |
| OpenRouter | 当前密钥限额和用量。未设限时记录未设限，无需授权读取组织点数 |

Cursor 和硅基流动中国站目前只能本地记录，无需为本轮核对提供密钥。

可直接复制下面几行发给维护者。金额可用差额或“一致”代替。请勿提交账号、邮箱、密钥、登录文件、完整日志或未遮挡的截图。

~~~text
客户端版本、Windows 版本
服务、站点和套餐类型
核对时间、时区和统计周期
对照的指标和单位
核对结果（一致／相差多少／无法读取）
如有异常，请简述提示和复现步骤
~~~

## 历史记录

下文保留当时的版本范围和证据状态，当前进度以上表为准。

### v0.0.24 来源复核

- Cursor 的[团队管理接口](https://cursor.com/docs/account/teams/admin-api)可用于团队用量统计，不能据此推算个人订阅的剩余额度。当前保留本地账号记录。
- SiliconFlow 中国站已公布[个人信息接口停用安排](https://docs.siliconflow.cn/docs/release-notes/overview?release=api-service-adjustment-userinfo-endpoint-deprecation)。未确认新的余额读取途径，继续停用旧接口。
- 以上两项仅核对公开文档，未调用实际账号或会话。

### 0.0.5 实现记录

智谱 GLM 仅接入中国站个人版 Coding Plan，依据[官方插件与脚本](provider-research.md#智谱-glm)。[命令说明](cli.md) · [离线审查](reviews/v0.0.5.md)

实测阻塞原因是缺少已授权套餐账号与同期对照读数。对账时记录插件版本、时区和套餐，分别比对 TOKENS_LIMIT 与 TIME_LIMIT。对照同周期两次用量，确定百分比方向，再检查窗口单位、重置时间与工具调用次数。核验前不推算剩余百分比或折成现金，不计入九家实测。

### 0.0.4 实现记录

[使用说明](quota.md) · [离线审查](reviews/v0.0.4.md)。两家均缺少经授权的实际套餐与同期官方读数，暂不计入实测。下一步分别记录以下证据。

- Claude Code 在首次响应前、首次返回、跨重置点时的双窗口数据。按同一时区换算 Unix 秒，对照状态栏，检查停止更新后是否过期。
- Codex 记录客户端版本、登录方式与当前账号是否匹配。逐桶核对时长、剩余比例、重置点及积分。切换账号后重新确认归属，禁止沿用上次映射。

### 0.0.3 实现记录

DeepSeek、Kimi 和 OpenRouter 已通过[离线实现验收](reviews/v0.0.3.md)。未使用授权真实账号，三家待按下列步骤对账。该版本其余六家尚未接入。

### 0.0.11 实现与核验记录（2026-12-18）

| 任务 | 服务 | 已实现范围 | 证据与测试 | 阻塞 / 下一步 |
| --- | --- | --- | --- | --- |
| 2.10 | GitHub Copilot | `refresh <ID> --copilot-runtime <绝对 copilot-runtime.exe>`：交互确认别名/登录归属/路径后，经官方 `copilot-sdk 2.0.16-preview.5` 的 `account.getQuota` 查询，解析 `quotaSnapshots`，保留无限量、零次、缺值与 `resetDate`；保存按账号隔离快照，供 `status --json`、摘要、明细与历史读取；不保存 runtime 路径、不读取/保存 GitHub 凭据、不回显上游正文 | [调研复核](provider-research.md#github-copilot任务-210)、`crates/agentmochi-adapters/src/copilot.rs`、`crates/agentmochi-cli/src/copilot.rs`、`tests/copilot_quota.rs`（无限量/零次/缺值/重置周期、超时、鉴权失败、429 等待与恢复、路径校验、非交互拒绝、无路径泄漏）。模拟通过，不计真实对账 | 未用真实 Copilot 账号与 IDE/账户页核对；`account.getQuota`/`resetDate` 为实验性线协议，需要用官方 runtime 版本与脱敏样例对账（记录套餐、runtime 版本、时区、剩余比例、used/entitlement、重置时间）。v0.0.23 起可在设置单独授权自动监控，路径与登录指纹由 Windows DPAPI 保护 |
| 2.9 | Cursor | 无个人剩余查询路径：保持 `unsupported`，在 `providers`、`status --json` 的 `reason` 与面板明细写明“官方仅提供团队 Admin API，团队数据不作为个人剩余”；不发起请求 | [调研复核](provider-research.md#cursor任务-29)、`tests/unavailable_providers.rs` 验证 Cursor/SiliconFlow 零请求与明确原因 | 阻塞原因：Cursor 无官方公开个人额度/剩余 API（论坛官方回复确认），团队 Admin API 仅团队管理数据，第三方内部接口不作为可信来源。下一步：等待官方个人 API 或独立评审团队用量范围；真实账号对照需 Pro 个人页与 Admin API 分开记录 |
| 2.4 | SiliconFlow 中国站 | 停止轮询旧 `/v1/user/info`；保持 `unsupported`，在 `providers`、`status --json` 的 `reason` 与面板明细写明旧接口 2026-08-14 停服及暂无公开替代接口；不抓取浏览器会话、不以控制台跳转冒充接入 | [调研复核](provider-research.md#siliconflow-中国站任务-24)、官方停服公告与更新日志、`tests/unavailable_providers.rs` 验证零请求与明确原因 | 阻塞原因：官方仅公告后续适时提供账户替代 API，截至 2026-12-18 尚未发布；国际站不能替代中国站。下一步：跟踪官方公告，新增替代接口后补解析与真实账号对账 |

依赖记录：新增 `copilot-sdk = 2.0.16-preview.5`（MIT，Rust 1.94+），通过 `default-features = false, features = ["runtime"]` 使用，避免 SDK 默认构建期下载/内嵌原生 Runtime；`.cargo/config.toml` 设置 `COPILOT_SKIP_CLI_DOWNLOAD=1`；`Cargo.lock` 新增 80 个传递包（含 `ureq 3.4.2`、`native-tls 0.2.18`、`openssl 0.10.82`、`tar 0.4.47`、`zip 9.10.0` 等），不升级既有依赖版本。构建影响：首次编译增加约 1 分钟量级，离线锁定构建通过（需先预取这些 crate）；运行时不下载 Runtime，用户需显式提供官方 `copilot-runtime.exe`。

## 如何判定一家通过

1. 记录服务、套餐、客户端版本、测试时间与时区、数据来源及授权方式。先确认允许使用的读取方式。缺少可用来源时标为暂不支持。
2. 在授权测试账号上与同一时间段的服务方页面或官方工具核对主指标、单位、周期和重置时间。按参照界面的显示精度比较，若期间有消费则重新取样。
3. 留下脱敏输入样例、期望快照和实际快照。复测缺字段、过期授权、限流和恢复，检查其余服务的刷新。模拟样例只能证明解析行为。
4. 仅在主指标一致且异常处理通过时计入覆盖数。同一服务多个账号只算一家。未测试的套餐和次要指标单独列出，禁止推及全平台。

| 日期 / 构建 | 服务 / 套餐 | 参照值与时间 | 实测值与时间 | 异常用例 | 证据位置 | 结论 / 限制 |
|---|---|---|---|---|---|---|
| 2026-12-28 / v0.0.24 | Codex / 本机 ChatGPT 登录 | 同轮 app-server 响应 | 单窗口、重置秒、已用比例、积分相符，隔离调度再次成功 | 离线复现登录变化、限流、超时和缺失数据 | [记录](reviews/v0.0.24.md) | 本轮已返回指标通过 |
| 2026-12-28 / v0.0.24 | DeepSeek / 余额 API | 两次同轮余额响应 | 币种、总额、赠金、充值金和 API 可用标志一致，定时刷新成功 | 实测提前跳过和撤销，离线复现多币种、401、429 和断网 | [记录](reviews/v0.0.24.md#deepseek) | 本次返回的单一币种通过 |

证据中仅使用虚构账号标识。禁止保存真实密钥、请求头、原始会话、未经检查的截图或响应正文。
