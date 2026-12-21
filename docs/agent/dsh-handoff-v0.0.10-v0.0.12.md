# DSH 工作记录 · v0.0.10 至 v0.0.12

## 初始状态（2026-12-18）

- 仓库：`D:\AgentMochi\AgentMochi`，分支 `main`，基线 `062186a`（v0.0.9）。
- 初始工作区差异：`docs/agent/collaboration.md` 已有他人修改；另有未跟踪的 `docs/agent/dsh-v0.0.10-v0.0.12.md`、`docs/agent/team-guide.html`、`docs/agent/team-guide.md`。以上均不触碰。
- 工作区版本号仍为 `0.0.9`；按任务书保留版本号、OpenSpec 原始勾选与路线图，由 Codex 复核后处理。
- 开始开发时已运行 `cargo test --workspace --locked` 核对基线：263 项通过；最终工作区 328 项通过。

## 进度表

| 版本 | 任务号 | 状态 | 说明 |
| --- | --- | --- | --- |
| v0.0.10 | 5.2、6.1 | 自审通过 | 设置、导入导出、多账号管理 |
| v0.0.11 | 2.10、2.9、2.4 | 自审通过 | GitHub Copilot SDK 接入；Cursor、SiliconFlow 明确不可用与原因 |
| v0.0.12 | 5.3、5.4、5.5 | 自审通过 | 预测、通知与各服务独立 AI 娘提醒（临时占位美术） |

## v0.0.10（5.2、6.1）· 2026-12-18 · 自审通过

### 改动文件

- 新增 core：`crates/agentmochi-core/src/settings.rs`、`accounts.rs`、`transfer.rs`；修改 `lib.rs`、`model.rs`（Provider 增加 Ord）、`summary.rs`（默认摘要账号、告急标签上下文）、`Cargo.toml`（windows-sys 启用 SystemInformation 读取本地时间，无新增依赖）。
- 新增 CLI：`crates/agentmochi-cli/src/settings.rs`、`accounts.rs`、`tests/settings_accounts.rs`；修改 `main.rs`、`lib.rs`、`panel.rs`、`monitor.rs`、`records.rs`、`summary.rs`、`cache.rs`、`claude.rs`、`coordination.rs`。
- 新增 Windows：`crates/agentmochi-windows/src/settings_window.rs`；修改 `lib.rs`、`menu.rs`、`interact.rs`、`details.rs`、`overlay.rs`、`tray.rs`、`autostart.rs`。
- 文档：新增 `docs/settings.md`；更新 `CHANGELOG.md`、`README.md`、`README.zh-CN.md`、`docs/README.md`、`docs/local-data.md`、`docs/tray.md`、`docs/panel.md`、`docs/monitor.md`。未修改 OpenSpec 勾选、路线图、协作规范或任务书。

### 运行入口

- 托盘/摘要右键「设置…」打开原生设置窗口；支持中英文、登录自启、显示、刷新、提醒阈值、AI 娘提醒开关、历史保留期（v0.0.12 已按新版 5.5 移除常驻静帧入口，旧配置字段兼容规范为 false）。
- `agentmochi settings show [--json]`、`settings set <键> <值>`、`settings export/import <文件>`、`settings cleanup`。
- `agentmochi account add <服务> <标签> [--enabled]`、`list`、`rename`、`enable`、`disable`、`default`、`delete`；`history clear <ID>`。
- 明细窗新增「切换查看账号」；切换只改麻薯摘要与默认查看对象，文案与 CLI 均明确不改变第三方登录、配置或计费。

### 测试与自审

- 新增 `tests/settings_accounts.rs` 7 项：重启后语言/保留期/超期清理、导出无凭据/导入禁用新账号、坏文件与写入失败回滚、账号全生命周期/默认摘要/删除隔离、禁用后撤销授权并丢弃迟到响应、阈值倒置拒绝、history clear 需确认。
- 新增 core/windows 单元测试：设置存储校验与回滚、账号 ID 单调不复用、导入白名单/版本校验、默认摘要与告急标签、自启 set 幂等/外来值保护、设置窗口布局与双语标签、菜单设置入口与英文标签。
- `git diff --check` 通过；`openspec validate add-agentmochi-windows-mvp --strict` 通过。
- `& .\scripts\Test-DshWorkspace.ps1 -Release` 通过（fmt、clippy -D warnings、全工作区测试、release build、`agentmochi.exe --version` 输出 0.0.9，因版本号按任务书留待 Codex 处理）。
- 自审发现并修复：测试夹具金额阈值与摘要告急语义不符（改用 OpenRouter 百分比）、清理测试样本顺序导致过早被清理、SafeMetric 缺 `limit_state`、设置窗口布局需用实际客户区尺寸、移除未使用代码/导入、统一 fmt。

### 未验证项

- 设置窗口、托盘/摘要菜单与登录自启真实交互未在真实桌面点击验证（仅在离线测试中验证纯逻辑与布局）；人工步骤：启动托盘打开设置窗口，切换语言/阈值/保留期并重启，核对 HKCU Run 仅在显式勾选时变化。
- 外部皮肤包、其他显示模式、仪表盘未实现（按任务书不伪装）；金额阈值在摘要中的风险生效留待 v0.0.12 统一风险引擎。
- 未执行真实账号对账。

## v0.0.11（2.10、2.9、2.4）· 2026-12-18 · 自审通过

### 改动文件

- 新增适配器解析：`crates/agentmochi-adapters/src/copilot.rs`、`lib.rs`（导出 Copilot 类型/解析）。
- 新增 CLI：`crates/agentmochi-cli/src/copilot.rs`（官方 SDK 调用、路径校验、确认、快照/历史/调度/诊断）、`tests/copilot_quota.rs`、`tests/unavailable_providers.rs`；修改 `refresh.rs`、`main.rs`、`report.rs`、`cache.rs`、`summary.rs`、`panel.rs`、`status.rs`、`addkey.rs`、`lib.rs`、`Cargo.toml`（新增 `copilot-sdk 2.0.16-preview.5`，只启用 `runtime`）。
- 新增 `.cargo/config.toml`（`COPILOT_SKIP_CLI_DOWNLOAD=1`，禁止构建期下载/内嵌原生 Runtime）；修改 `Cargo.lock`（仅新增 80 个传递依赖，无既有版本升级）。
- 文档：新增 `docs/copilot.md`；更新 `docs/provider-research.md`（2026-12-18 官方资料复核链接、日期、范围、认证与阻塞）、`docs/providers.md`（逐家已实现范围/证据/阻塞/下一步）、`docs/cli.md`、`docs/README.md`、`docs/licenses.md`、`CHANGELOG.md`。

### 运行入口

- `agentmochi refresh <Copilot账号ID> --copilot-runtime <绝对 copilot-runtime.exe 路径>`：交互确认别名、当前 GitHub Copilot 登录归属与路径后，经官方 SDK `account.getQuota` 单次查询；成功写 `snapshots/github_copilot/<id>.json`，供 `status --json`、摘要、明细、历史读取。
- `agentmochi providers`、`status --json`（新增可选 `reason`）、面板明细写明 Cursor 与 SiliconFlow 中国站不可用原因。

### 测试与核验

- Copilot 解析单元测试：无限量（`entitlementRequests=-1` / `isUnlimitedEntitlement`）、零次（0/0）、缺值、重置周期（ISO 日期、RFC3339 带时区/小数秒、闰年、非法日期）；摘要显示 `∞`，不缺零。
- `tests/copilot_quota.rs` 4 项：成功快照→status/摘要/明细/历史且无路径泄漏；超时、鉴权失败、429 等待（等待期内不启动 Runtime）与恢复保留旧值；缺值不补零且路径在确认前校验；非交互 CLI 取消且不启动 Runtime。
- `tests/unavailable_providers.rs`：Cursor/SiliconFlow 刷新与状态均为 `unsupported` + 明确 `reason`，传输零请求，面板不给刷新入口。
- 依赖来源/许可/兼容核对：官方 `copilot-sdk`（MIT，Rust 1.94+，crates.io/GitHub）；`.cargo/config.toml` 避免构建期网络下载；`docs/licenses.md` 记录新增包。
- `git diff --check`、`openspec validate add-agentmochi-windows-mvp --strict` 通过；`& .\scripts\Test-DshWorkspace.ps1 -Release` 通过（fmt、clippy -D warnings、全工作区测试、release build、`--version` 输出 0.0.9）。
- 自审发现并修复：copilot_quota 摘要测试错误预期 1%（实际最严重为零次 0%）；面板测试旧断言（Copilot/Cursor/SiliconFlow 均提示 providers）改为新行为；格式与未使用导入清理。

### 未验证 / 阻塞

- 2.10 GitHub Copilot：未用真实 Copilot 账号、真实官方 `copilot-runtime.exe` 或 IDE/账户页对账；`account.getQuota`/`resetDate` 为实验性线协议，需记录套餐、Runtime/SDK 版本、时区及字段对照。未启用后台常驻监控（不保存 Runtime 路径）。
- 2.9 Cursor：阻塞，无官方公开个人剩余额度 API；团队 Admin API 仅团队用量/支出，不作为个人剩余；未抓取浏览器会话、未猜内部接口。
- 2.4 SiliconFlow 中国站：阻塞，旧 `/v1/user/info` 已于 2026-08-14 停服，截至 2026-12-18 无公开替代接口；不轮询旧路径、不以控制台跳转冒充接入。
- 真实账号通过数仍为 0/9，模拟测试不计入实测。

## v0.0.12（5.3、5.4、5.5）· 2026-12-18 · 自审通过

### 角色方向纠正与素材状态

- 按任务书「5.5 最新要求 · 仅右下角短时预警」、`docs/ai-characters.md` 与更新后的 OpenSpec：角色为**按服务独立的二次元女性拟人 AI 娘**，不统一麻薯团子换色；按服务绑定、按触发账号显示服务与账号标签，OpenRouter 标明平台不冒充具体模型，Codex 与 ChatGPT 娘映射标为待定稿。
- 只有额度首次进入预警或风险升级时，才在屏幕右下角工作区短暂显示对应 AI 娘（困倦/萎靡/预测慌张）；首次采样只建基线，连续同级读数、恢复和普通查询错误均不弹角色（规则只约束角色动画；后台监控、摘要与独立 Toast 保留）。恢复需新有效读数确认，网络恢复不代表额度恢复。Toast 可独立开关并区分困倦/萎靡/预测慌张/错误/恢复。
- 内置 9 服务 × 6 状态素材为程序化临时原创占位图（Apache-2.0，`crates/agentmochi-windows/assets/characters/README.md`），仅验证加载/绑定/动画/透明窗口/回退；**最终角色原画和动画未制作，角色美术不计完成**，待后续设计阶段定稿；参考图/二创图未打包。
- 默认 6 帧 × 333 ms（约 2 秒）播放后 `KillTimer`、完全隐藏并释放 DIB/DC/位图，不抢焦点、不保留静帧或待机循环。设置窗口与 CLI 已移除常驻入口；旧 `character_resident` 配置与导入导出兼容读取但规范为 `false`，不得使角色常驻。

### 改动文件

- core 新增：`crates/agentmochi-core/src/forecast.rs`、`risk.rs`、`alerts.rs`；修改 `lib.rs`、`history.rs`（`range_samples`）、`summary.rs`（统一风险覆盖 `summarize_with_risk`）、`settings.rs`（AI 娘注释、`SkinChoice` 改名与 `builtin_mochi` 兼容别名、旧 resident 规范为 false、移除表单常驻字段）、`model.rs`、`transfer.rs`（导入导出兼容规范化）。
- CLI 新增：`crates/agentmochi-cli/src/risk.rs`、`tests/forecast_alerts.rs`；修改 `summary.rs`、`panel.rs`、`monitor.rs`（提醒事件队列、静音动作、设置线程）、`refresh.rs`、`main.rs`、`lib.rs`、`settings.rs`（AI 娘/占位提示、移除 resident 设置入口）、`accounts.rs`（删除清理提醒记录）。
- Windows 新增：`src/character.rs`（服务绑定资源解码、状态映射、损坏回退）、`src/character_window.rs`（逐像素 Alpha 分层窗、播放状态机、结束完全隐藏并释放资源、拖动/点击/右键菜单、仅预警/升级事件可弹）、`assets/characters/**`（9×6 临时 `.mchi`、生成脚本、预览、来源/许可 README）；修改 `lib.rs`（`UiEvent`、`event_shows_character`、桌面全屏/勿扰检测）、`tray.rs`（事件消费、Toast、角色窗口、独立渠道开关与仅预警/升级角色规则）、`settings_window.rs`（AI 娘中英文提示、移除常驻复选框）。
- 文档：新增 `docs/alerts.md`、`docs/characters.md`；更新 `docs/settings.md`（衔接外部 AI 娘方向说明与仅短时预警/无静帧/旧配置兼容）、`docs/README.md`、`docs/summary.md`、`docs/panel.md`、`docs/local-data.md`、`docs/licenses.md`、`README*.md`、`CHANGELOG.md`。
- 外部协作变化记录：执行期间发现 `ROADMAP.md`、`docs/acceptance.md`、`docs/agentmochi-requirements.md`、`docs/ai-characters.md`、`docs/settings.md`、任务书 5.5 章节及 `openspec/**` 被外部（项目负责人/Codex）更新为 AI 娘方向与「仅右下角短时预警」要求；DSH 未重置/回退这些改动，并按最新版要求调整实现与测试。`docs/agent/collaboration.md` 与 `team-guide.*` 为初始已有改动，未触碰。OpenSpec 勾选、路线图、版本号未由 DSH 修改。

### 运行入口与行为

- `agentmochi tray` 托盘/摘要/明细展示统一风险；后台刷新或手动动作刷新后事件进入 UI 队列：Toast 按开关展示五类状态，AI 娘仅在困倦/萎靡/预测慌张且角色开关开启时显示对应服务临时角色，约 2 秒后完全隐藏并释放资源；单击角色打开对应账号明细，右键忽略本次/静音一小时/换肤与角色设置，可拖动且不抢焦点。
- 明细显示原始值、风险级别、重置时间（UTC/周期关键字）、订阅近 30 分钟样本依据/速率/预计耗尽与是否严格早于重置、七日余额日均/可用天数、以及无法估算原因；`alerts.json` 保存基线/错误/冷却/静音，跨重启持久化。
- 全屏、系统勿扰、账号静音、自定义免打扰时段抑制弹出且不补发；授权/查询错误单独记录不覆盖上次有效额度；重置已到但无新样本时保持等待，不弹恢复/错误角色；新有效读数确认恢复时只更新摘要/明细及独立 Toast，不弹角色。

### 测试与自审

- core 单元测试新增：预测（订阅/余额/回升/跨周期/断档/重置已过/严格边界）、风险（阈值边界、可配置、币种、不跨币种比金额、预测/余额预测、授权失效、不可信数据）、提醒（首次基线、40%→3% 直降、重复、升级、降级、恢复确认、重置等待、错误独立、网络恢复静默、全屏/静音/勿扰/时段抑制不补发、重启持久化与损坏文件保护、旧 resident 规范为 false）。
- CLI 新增 `tests/forecast_alerts.rs` 8 项：订阅预测边界与摘要/明细展示、七日余额警告及充值停止估算、首次基线/直降/升级/恢复/重启/冷却、抑制不补发、查询错误与网络恢复、Copilot 预测慌张事件与 provider/账号标签、重置等待不弹恢复/错误、Toast/角色开关独立与 `builtin_mochi` 兼容；`tests/settings_accounts.rs` 等既有测试通过。
- Windows 新增：9 服务资源可解码且互不相同、损坏回退、事件→角色状态与仅预警/升级可弹规则、播放 2 秒结束停表/隐藏状态机、无静帧残留、透明合成与标签布局、设置窗口移除常驻入口后的布局与双语标签。
- 自审发现并修复：预测回升判断曾反向；重置等待曾误发错误/恢复事件（改为保持等待、保留上次有效状态）；跨币种金额曾被比较（改为不跨币种比金额）；错误/恢复角色曾与最新 5.5 冲突（改为不弹角色，仅摘要/明细/Toast）；`SkinChoice` 更新为 AI 娘命名并保留 `builtin_mochi` 兼容；旧 `character_resident=true` 配置/导入曾可能保留静帧（改为规范 false 并移除设置/CLI 入口）；删除账号补充清理提醒状态；清理未使用代码与格式化。
- 最终检查（同一 PowerShell 会话）：`git diff --check` 通过；`& .\scripts\Test-DshWorkspace.ps1 -Release` 通过（fmt、clippy `-D warnings`、全工作区 328 项测试、release 构建、`agentmochi.exe --version` 输出 0.0.9，版本号按任务书留待 Codex 处理）；`openspec validate add-agentmochi-windows-mvp --strict` 通过。本机 PowerShell 执行策略限制下先以 `Set-ExecutionPolicy -Scope Process Bypass` 放开进程级策略后运行，未修改系统策略。

### 未验证 / 待人工复核

- 真实桌面人工步骤（一次性测试账户/测试机）：打开托盘确认右下角 AI 娘只在首次预警或升级出现、1–3 秒内完全消失且鼠标可正常操作下方应用；核对无焦点抢占、拖动、单击明细、右键忽略/静音/设置；在 100%/125%/150% DPI 观察角色与任务栏不重叠；触发全屏/勿扰/静音/自定义时段确认不弹出且退出后不补发；验证 Toast 与角色分别关闭；恢复/查询错误时确认不弹角色；损坏测试素材确认回退该服务默认角色。
- 9 家真实账号对账仍为 0/9（Copilot 真实 Runtime、Cursor、SiliconFlow 阻塞项见 v0.0.11）；真实 Copilot Runtime 启动与 `account.getQuota` 未执行。
- 最终 AI 娘角色原画/动画未制作（临时占位素材）；任务 5.6 外部皮肤包、换肤编辑与更精细右下角定位尚未开始；未开始 v0.0.13。

## 八个开发任务最终状态表

| 任务 | 范围 | 状态 | 说明 |
| --- | --- | --- | --- |
| 5.2 | 双语设置与导入导出 | 自审通过 | 托盘/摘要设置入口，持久化、白名单导入导出与回滚、保留期清理；旧 resident 配置兼容规范化 |
| 6.1 | 多账号标签、启停、查看切换、删除 | 自审通过 | 添加/改名/默认摘要账号/切换查看/清空历史/确认删除与隔离；删除含提醒状态清理 |
| 2.10 | GitHub Copilot | 自审通过（待真实对账） | 官方 SDK `account.getQuota` 查询、无限量/零次/缺值/重置、快照/摘要/明细/历史；真实账号与 runtime 实测待补 |
| 2.9 | Cursor | 受阻 | 无官方公开个人剩余 API；团队 Admin API 不作为个人剩余；零请求且明确原因 |
| 2.4 | SiliconFlow 中国站 | 受阻 | 旧 `/v1/user/info` 2026-08-14 停服，截至 2026-12-18 无公开替代接口；零请求且明确原因 |
| 5.3 | 风险预测 | 自审通过 | 订阅同周期 30 分钟三样本、七日余额、严格早于重置、回升/跨周期/断档/充值停止、估算说明；core/CLI 测试通过 |
| 5.4 | 阈值、Toast 与去重 | 自审通过 | 统一风险、可配阈值、币种、首次基线、冷却/升级/恢复/重启、抑制不补发；core/CLI 测试通过 |
| 5.5 | 按服务 AI 娘角色与提醒 | 自审通过（美术待定稿） | 独立服务资源、临时原创占位、仅预警/升级短时弹出、透明分层窗、不抢焦点、结束停表并释放、损坏回退、恢复/错误不弹、独立 Toast；最终原画/动画待设计 |

## 当前状态与下一步

- v0.0.10、v0.0.11、v0.0.12 的开发、测试与简单自审均已完成并保留工作区；未提交、未打标签、未发布，未开始 v0.0.13。等待 Codex 集中复核与正式勾选。

## 复现命令

```powershell
git rev-parse --show-toplevel
git status -sb
git log -1 --oneline
$env:OPENSPEC_TELEMETRY = '0'
openspec list --json
openspec status --change add-agentmochi-windows-mvp --json
openspec instructions apply --change add-agentmochi-windows-mvp --json
```
