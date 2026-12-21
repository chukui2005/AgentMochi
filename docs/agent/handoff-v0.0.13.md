# DSH 交接报告 · v0.0.13（4.4、4.5）

## 基线与环境

- 仓库：`D:\AgentMochi\AgentMochi`，分支 `main`，基线提交 `30978a7`（任务书基线一致）。
- 开始前工作区已有差异（均保留、未清理）：`M docs/agent/collaboration.md`、未跟踪的 `docs/agent/implementation-v0.0.13.md`、`docs/agent/team-guide.html`、`docs/agent/team-guide.md`。
- 开发期间观察到外部同时修改了 `docs/README.md`、`docs/acceptance.md`、`docs/agentmochi-requirements.md`、`docs/ai-characters.md`、`docs/characters.md`，并新增 `docs/ui-references.md`；这些不属于本次开发改动，DSH 未触碰、未回退。
- 未提交 Git、未修改版本号、未修改路线图、未勾选 OpenSpec 验收项、未开始 v0.0.14。
- 本机 DSH 沙箱环境下 `tempfile` 默认使用的 `%TEMP%` 创建目录会返回拒绝访问（Win32 5），且并行链接容易内存不足；验证时设置 `TEMP/TMP=.dsh-target\tmp`、`CARGO_BUILD_JOBS=1`、`CARGO_INCREMENTAL=0`。未修改用户环境或仓库配置。

## 4.4 任务栏六模式检查清单

- [x] 六种模式（智能、安静、固定、点阵、轮播、活跃）在 core 纯排序中实现，右键摘要/托盘菜单有「显示模式 / Display mode」子菜单，设置窗口有模式下拉框，CLI 有 `summary mode` / `settings set summary-mode`。
- [x] 智能模式默认最多三格；告急优先按告急、活跃、置顶、其余排序；置顶最多两家、顺序保留；支持拖动置顶格调序；告急解除后恢复原置顶顺序。
- [x] 安静模式平时只显示一个约 14 DIP 的可点击圆点（24 DIP 命中区），点击打开总览；开启告急优先且有告急时展示告急格，恢复后回到圆点。
- [x] 固定模式独立保存 2–4 家服务及顺序，不借用两家置顶上限，支持四家同屏；未选择或可用服务不足两家显示明确引导格。
- [x] 点阵模式每家启用服务一个约 16 DIP 小环（24 DIP 命中区），悬停/点击定位到对应服务；仅在有分母时绘制比例弧，未知值只画灰色轨道，不画成耗尽。
- [x] 轮播模式每页轮换 1–2 格，仅选已启用且状态正常的服务；默认仅置顶、可选全部；默认 10 秒、允许 3–60 秒并拒绝越界；悬停暂停，移开重新计满间隔；切换短暂淡入，命中区与内容同步；无人置顶或置顶项均不正常时显示可点击引导。
- [x] 活跃模式最近活动优先、最多两家，无有效活动回落智能排序。
- [x] 告急优先跨模式沿用：先预留告急格，多项按账号合并，`+N` 只计未露出服务；告急项不轮播、不重复展示；空间不足临时替换，解除后恢复；关闭告急优先后不强插告急格，面板仍可查看告急。
- [x] 空列表、仅一家、候选动态增删、全部告急、无剩余格均安全处理；布局/命中/点击/悬停逻辑有纯函数测试。
- [x] 中英文菜单与设置窗口文案更新；`summary.json` 旧配置缺字段时保留原设置并使用智能模式；重启后读取持久化偏好。
- [x] 切换模式只改 `mode`，不清空置顶、固定选择或账号授权；同步更新 CLI 帮助、摘要/设置/明细/CLI/本地数据文档与 CHANGELOG 未发布条目。
- [ ] Windows 真实桌面人工点击、缩放、拖动、淡入淡出观察与多 DPI 实机验证（离线布局/命中/颜色/时钟测试已通过，未伪造截图）。

## 4.5 活跃检测检查清单

- [x] 智能与活跃模式默认接入：已授权日志修改时间 + 同服务/账号/指标/单位/重置周期的相邻有效额度下降；不额外联网，不改变刷新、计费或后台授权。
- [x] 按服务显式授权/撤销入口：`agentmochi summary activity authorize <服务> <绝对路径>`、`revoke <服务>`、`status [--json]`；只接受已存在本地文件绝对路径，只调用 `fs::metadata`，不打开/读取正文、不扫描目录、不读取命令行或会话内容。
- [x] 文件修改时间在 1 秒摘要轮询周期内生效（10 秒内）；首次发现只建基线；重复同一时间戳不续期；时间回退、文件消失、无权限安全降级。
- [x] 进程存在只作辅助记录，不单独判活或延长有效期。
- [x] 额度下降仅比较同键相邻有效读数；首次基线、重复快照、过期/错误、充值回升、周期重置、不同币种/单位与跨账号差值均不误判。
- [x] 默认 180 秒过期、窗口可配置（1–86400 秒）；179 秒有效、180 秒回落；按最近活动时间降序、按服务去重、同时间按服务稳定顺序。
- [x] 撤销授权或禁用/删除账号后立即清除对应来源活跃状态；重新启用不恢复旧活跃状态。
- [x] 日志路径与授权只存 `activity_sources.json`，不进入导出包、设置 JSON 或诊断日志；`activity_state.json` 仅存服务/账号/指标键与时间，不含路径或正文；损坏文件安全降级且不覆盖。
- [x] 活动变化只影响摘要顺序，不触发额外通知或角色动画。

## 改动文件

### 新增

- `crates/agentmochi-core/src/activity.rs`：活跃检测纯逻辑（日志基线/时间回退/过期、额度同键比较、撤销与禁用清理、排序去重、状态校验与单元测试）。
- `crates/agentmochi-cli/src/activity.rs`：授权来源文件、状态持久化、文件元数据探测、本地额度读数提取、`status` 与账号禁用清理。
- `crates/agentmochi-cli/tests/summary_modes_activity.rs`：六模式、旧配置迁移、CLI 边界、日志/额度活跃、重启恢复、撤销/禁用、损坏输入与导出隐私集成测试。
- `docs/agent/handoff-v0.0.13.md`：本交接报告。

### 修改

- core：`src/summary.rs`（六模式、固定/安静/点阵/轮播/活跃、`CarouselClock`、`SummaryMode`、`Preferences` 扩展、引导/圆点标记、`reorder_pins`、可注入时间与页数）、`src/settings.rs`（`SettingsForm` 新字段与校验/应用）、`src/transfer.rs`（导出/导入新摘要字段与旧导出兼容）、`src/model.rs`（`Provider::ALL`）、`src/lib.rs`（导出 activity 模块）、`tests/summary.rs`。
- CLI：`src/summary.rs`（偏好文件新字段与旧配置兼容、`mode/fixed/carousel/active-window/activity` 命令、输入校验）、`src/settings.rs`（`SettingsView`、文本/JSON、`settings set` 新键、导入校验）、`src/panel.rs`（活跃接入、轮播时钟/指定页、语言）、`src/risk.rs`（活跃与可注入时间摘要）、`src/monitor.rs`（轮播时钟、悬停暂停动作、置顶调序动作）、`src/accounts.rs`（禁用/删除清理活跃状态）、`src/main.rs`（帮助）、`src/lib.rs`。
- Windows：`src/lib.rs`（`Action::Mode/CarouselPause/ReorderPins`）、`src/menu.rs`（六模式子菜单文案/命令）、`src/tray.rs`（托盘模式子菜单）、`src/overlay.rs`（圆点/小环布局与绘制、轮播淡入与定时器、悬停暂停、拖动置顶调序、引导格）、`src/settings_window.rs`（模式下拉、固定服务、轮播范围/间隔、活跃窗口、中英文标签与布局）、`src/interact.rs`（圆点/引导可点击与点阵服务定位）。
- 文档：`docs/summary.md`、`docs/settings.md`、`docs/panel.md`、`docs/cli.md`、`docs/local-data.md`、`CHANGELOG.md`（未发布条目）。

## 入口与六模式操作步骤

1. 运行 `agentmochi tray`，右键任务栏摘要或托盘图标，打开「显示模式 / Display mode」子菜单选择六种模式之一；当前模式带勾选。
2. 右键摘要服务格可置顶/取消置顶（最多两家）；按住已置顶格拖到另一置顶格可调整顺序。
3. 右键「设置…」打开原生设置窗口：选择显示模式、填写固定服务（2–4 个服务标识，空格/逗号分隔，按顺序）、勾选轮播包含全部正常服务、填写轮播间隔（3–60）与活跃窗口（1–86400），保存后在后台写入 `summary.json`，重启托盘仍生效。
4. CLI 等价入口：`summary mode <...>`、`summary fixed <2–4 个服务>`、`summary carousel pinned|all`、`summary carousel interval <3–60>`、`summary active-window <秒>`；`settings set summary-mode|fixed|carousel|carousel-scope|carousel-interval|active-window ...`。
5. 活跃检测日志授权：`summary activity authorize <服务> <绝对路径>`；查看 `summary activity status [--json]`；撤销 `summary activity revoke <服务>`。禁用账号使用 `account disable <ID>`，同时撤销后台授权并清除活跃状态。
6. 安静圆点左键打开总览；点阵小环悬停显示对应服务账号、左键定位；轮播悬停暂停、移开后重新计满间隔；固定/轮播候选不足时左键引导格打开总览。

## 测试与结果

### 新增/重点测试

- core `tests/summary.rs`：`smart_urgent_active_and_pins_restore_across_modes`、`quiet_fixed_dot_matrix_handle_dot_guidance_and_unknown_values`、`carousel_intervals_scope_pause_guidance_and_urgent_changes`、`active_mode_recent_order_max_two_and_falls_back_to_smart`，以及既有告急合并/折叠/恢复回归全部通过。
- core `src/activity.rs`：`log_requires_forward_mtime_change_and_expires_at_180_seconds`、`log_missing_denied_rollback_and_future_time_degrade_safely`、`process_presence_never_marks_or_extends_active`、`quota_decline_requires_adjacent_valid_same_key_readings`、`quota_rejects_invalid_stale_cross_currency_account_and_period_reset`、`revoke_disable_window_and_ordering_are_deterministic`、`same_timestamp_is_deduped_by_provider_and_stably_sorted`、`tracker_round_trips_without_paths_and_validates`。
- CLI `tests/summary_modes_activity.rs`：`old_summary_config_keeps_old_fields_and_defaults_to_smart`、`cli_modes_fixed_carousel_and_active_window_validate_and_persist`、`corrupt_or_out_of_range_new_preferences_are_safely_hidden`、`quiet_fixed_dot_carousel_build_from_cli_preferences`、`log_authorization_detects_change_within_ten_seconds_expires_and_revokes`、`quota_decline_repeated_sampling_currency_and_period_reset_rules`、`activity_corrupt_files_and_export_privacy_are_safe`、`settings_cli_exposes_and_imports_new_summary_preferences`、`activity_authorization_rejects_relative_directory_and_missing_paths`、`disabling_account_stops_detection_and_clears_source_activity_immediately`。
- Windows：`menu::tests::context_menu_switches_all_six_modes_without_touching_pins`、`interact::tests::quiet_dot_and_guide_are_clickable_and_dot_matrix_maps_services`、`overlay::tests::quiet_dot_and_dot_matrix_layouts_are_scaled_and_clickable`、`overlay::tests::carousel_fade_progress_and_blend_stay_in_range`、`settings_window::tests::layout_keeps_all_controls_inside_client_at_common_dpis`、`settings_window::tests::labels_are_bilingual_and_do_not_offer_unimplemented_skins`。
- core `src/settings.rs`：`form_applies_six_mode_preferences_and_preserves_pins`。

### 验证命令结果

- `cargo fmt --all -- --check`：通过。
- `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`：通过。
- `cargo test --workspace --locked --offline`：全部通过（最终数量见下节复验记录；3 项桌面冒烟测试按既有 `#[ignore]` 保留）。
- `scripts/Test-DshWorkspace.ps1 -Release`：见下节最终复验记录。
- `openspec validate add-agentmochi-windows-mvp --strict`：见下节最终复验记录。
- `git diff --check`：见下节最终复验记录。

## 自审发现与修复记录

1. **活动状态基线未持久化（自审发现）**：`update_activity` 首轮只保存有活跃/额度状态的文件，导致仅建立日志基线时不落盘，重启或下次读取会把同一文件当首次发现而永远不判活。改为只要跟踪器发生变化就原子保存 `activity_state.json`（空根目录仍不创建任何文件）。
2. **轮播页测试预期错误**：核心测试把 `now=19` 的页误期望为第 0 页；修正为第 1 页并保留 10 秒边界断言。
3. **`SetCapture/ReleaseCapture` 导入模块错误**：首次放在 `WindowsAndMessaging` 导致编译失败，改为 `Input::KeyboardAndMouse`。
4. **Clippy 严格模式修复**：移除冗余 `pages` 绑定、为多参数核心函数加显式允许、合并 overlay 嵌套 if、改用 `Range::contains`、去掉 `NULL_BRUSH` 多余转换、调整 panel 时钟借用。
5. **Windows 设置窗口旧断言**：更新“仅提供智能模式”旧文案断言为新六模式与活跃授权说明，并补充布局/固定服务解析测试。
6. **沙箱测试环境**：`%TEMP%` 下 `tempfile` 返回 Win32 5；用工作区 `.dsh-target\tmp` 作为临时目录完成验证，未修改用户环境。并行链接内存不足时按任务书 `CARGO_BUILD_JOBS=1` 执行。
7. **首次失败错误记录**：`cargo test --workspace` 在未限制并行链接时出现 `LINK : fatal error LNK1102: 内存不足`；设置 `CARGO_BUILD_JOBS=1` 后消失。首次核心测试因 `%TEMP%` 权限出现 `PathError ... Os { code: 5, kind: PermissionDenied }`；改用工作区临时目录后通过。

## 剩余风险与未实测项

- Windows 真实桌面：未实际启动托盘点击六模式、拖动置顶、观察轮播淡入淡出、验证 100%/125%/150%/168 DPI 命中区与任务栏自动隐藏/多屏；仅有纯函数布局、命中、颜色与状态机离线测试，未伪造截图或实测结果。
- 日志检测真实文件系统：修改时间 10 秒内生效、文件被删除/无权限/时钟回退使用临时文件与注入时钟测试；未在真实受 ACL 限制的用户日志目录、杀毒占用或网络盘上实测。
- 额度下降依赖本地快照/Claude 样本；GLM 原始百分比方向未实测，因此不用于活跃下降判断；Codex/Cursor/SiliconFlow 等无本地有效读数时不产生额度活跃信号。
- 活跃检测不读取进程；进程存在仅保留辅助 API 测试，未接入真实进程枚举，符合“不可单独判活或延长”要求。
- 真实九家账号对账仍为 0/9，全部测试使用临时目录、虚构账号与虚构数值。
- 设置窗口真实控件交互（下拉框选择/保存/重启）仅在离线布局、标签和纯解析测试中验证，桌面冒烟测试保持 `#[ignore]`。
- 外部同时修改的文档与新增 `docs/ui-references.md` 未触碰，等待 Codex 统一处理；OpenSpec 勾选、路线图、版本号未由 DSH 修改。

## 最终复验记录

- `& .\scripts\Test-DshWorkspace.ps1 -Release`（进程级 `Set-ExecutionPolicy -Scope Process Bypass`，工作区 `.dsh-target\tmp` 作为临时目录，`CARGO_BUILD_JOBS=1`、`CARGO_INCREMENTAL=0`、`OPENSPEC_TELEMETRY=0`）：退出码 `0`，输出 `DSH workspace checks passed`；fmt、Clippy `-D warnings`、全工作区测试与 Release 构建通过；Release 冒烟 `agentmochi.exe --version` 输出 `AgentMochi 0.0.12`（版本号按要求未改）。
- 全工作区测试统计：**356 passed，0 failed，3 ignored**（3 项为既有需真实桌面窗口的 `#[ignore]` 冒烟测试；基线 328 项，新增 28 项通过）。
- `openspec validate add-agentmochi-windows-mvp --strict`：退出码 `0`，输出 `Change 'add-agentmochi-windows-mvp' is valid`。
- `git diff --check`：退出码 `0`，无空白错误（外部并发修改的 `docs/ai-characters.md`、`docs/characters.md` 仅有既有 CRLF/LF 提示）。
- `git status --short`：保留原有 `docs/agent/collaboration.md`、任务书与 `team-guide.*` 差异，以及外部并发修改的 `docs/README.md`、`docs/acceptance.md`、`docs/agentmochi-requirements.md`、`docs/ai-characters.md`、`docs/characters.md` 和未跟踪 `docs/ui-references.md`；本次新增/修改源码、测试、文档与 `docs/agent/handoff-v0.0.13.md` 均保留在工作区，未提交 Git。

最终只声明本版开发与自审结果；正式验收由 Codex 执行。
