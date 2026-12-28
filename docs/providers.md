# 九家服务接入与核验表

[文档目录](README.md) · [官网与开源实现对照](provider-research.md) · [原始简报 §4.1](agentmochi-requirements.md)

截至 [v0.0.24 Beta](reviews/v0.0.24.md)，9 家中有 7 家具备查询或样本读取路径。Codex 和 DeepSeek 均已完成真实接入与官方接口数据核对。实测范围限于本轮可用的账号。操作步骤见[连接服务](getting-started.zh-CN.md#连接服务)。

[中转站](releases/v0.0.17.md)单独记录，[导入日报](releases/v0.0.19.md)也不计入服务对账。覆盖预览版至少需要 7 家实测通过，稳定版需要 9 家实测通过并满足[联合验收要求](acceptance.md)。

| 服务 | 用户要看到的主指标 | 待核对的数据与异常样例 | 状态 |
|---|---|---|---|
| Claude Code | 短周期、周剩余与重置时间 | statusLine 的 used_percentage 为已用比例，首次响应前与窗口缺失分别测试 | 待验证 |
| Codex | 各窗口剩余，积分单列 | 核对实际返回的窗口时长、重置时间、已用和剩余比例，分别比对积分。自动刷新前后检查登录归属 | 实测通过，限当前登录返回的窗口 |
| Cursor | 套餐剩余，按需消费另列 | 团队 Admin API 不能证明个人剩余，需核验个人来源 | 来源待确认（已记录阻塞） |
| GitHub Copilot | 账号权益剩余及周期 | 已接入官方 SDK account.getQuota；区分剩余比例、无限量、字段缺失与零次；待真实账号对账 | 待验证（离线实现完成） |
| DeepSeek | 各币种可用总额 | 按币种核对总额、充值金、赠金及 API 可用性，避免重复相加 | 实测通过，限本次返回的单一币种 |
| Kimi（Moonshot） | API 可用余额 | 区分现金、代金券与可用余额，不能套用 Kimi Code 订阅窗口 | 待验证 |
| 智谱 GLM | Coding Plan 剩余或 API 余额 | 先测个人版官方插件，确认百分比方向、计量单位和重置周期 | 待验证 |
| SiliconFlow 中国站 | 账户可用总额 | [旧接口已停服](provider-research.md)，2026-12-18 复核仍无公开替代接口；控制台跳转不算通过 | 接入受阻（明确不可用） |
| OpenRouter | 账户余额与单 Key 限额分列 | 仅有 Key 数据时明确标记作用范围，无限额不能当作余额无限 | 待验证 |

## v0.0.24 来源复核

- Cursor 的[团队管理接口](https://cursor.com/docs/account/teams/admin-api)可用于团队用量统计，不能据此推算个人订阅的剩余额度。当前保留本地账号记录。
- SiliconFlow 中国站已公布[个人信息接口停用安排](https://docs.siliconflow.cn/docs/release-notes/overview?release=api-service-adjustment-userinfo-endpoint-deprecation)。未确认新的余额读取途径，继续停用旧接口。
- 以上两项仅核对公开文档，未调用实际账号或会话。

## 0.0.5 实现记录

智谱 GLM 仅接入中国站个人版 Coding Plan，依据[官方插件与脚本](provider-research.md#智谱-glm)。[命令说明](cli.md) · [离线审查](reviews/v0.0.5.md)

实测阻塞原因是缺少已授权套餐账号与同期对照读数。对账时记录插件版本、时区和套餐，分别比对 TOKENS_LIMIT 与 TIME_LIMIT。对照同周期两次用量，确定百分比方向，再检查窗口单位、重置时间与工具调用次数。核验前不推算剩余百分比或折成现金，不计入九家实测。

## 0.0.4 实现记录

[使用说明](quota.md) · [离线审查](reviews/v0.0.4.md)。两家均缺少经授权的实际套餐与同期官方读数，暂不计入实测。下一步分别记录以下证据。

- Claude Code 在首次响应前、首次返回、跨重置点时的双窗口数据。按同一时区换算 Unix 秒，对照状态栏，检查停止更新后是否过期。
- Codex 记录客户端版本、登录方式与当前账号是否匹配。逐桶核对时长、剩余比例、重置点及积分。切换账号后重新确认归属，禁止沿用上次映射。

## 0.0.3 实现记录

DeepSeek、Kimi 和 OpenRouter 已通过[离线实现验收](reviews/v0.0.3.md)。未使用授权真实账号，三家待按下列步骤对账。该版本其余六家尚未接入。

## 0.0.11 实现与核验记录（2026-12-18）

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
