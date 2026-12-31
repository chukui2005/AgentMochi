# AgentMochi 版本路线图

[v0.1.4 正式版](https://github.com/chukui2005/AgentMochi/releases/tag/v0.1.4) 支持 Windows x64。可在任务栏同时显示多家用量，或每 10 秒轮换一家。八套高清精灵可按需安装。使用方法见[上手指南](docs/getting-started.zh-CN.md)。

下表按交付顺序列出各版本。完成状态见 [OpenSpec 任务表](openspec/changes/add-agentmochi-windows-mvp/tasks.md)、[服务核验表](docs/providers.md)和[联合验收记录](docs/acceptance.md)。任务编号按功能分组。早期设计保留在[产品评审稿](docs/product-review.md)。

| 版本 | 交付范围 | OpenSpec |
| --- | --- | --- |
| v0.0.1 | Rust 工作区、Windows 构建与 CI | 1.1–1.2 |
| v0.0.2 | 账号、额度模型、配置备份与 DPAPI | 1.3–1.4 |
| v0.0.3 | DeepSeek、Kimi、OpenRouter 单账号查询 | 2.1.1–2.3、2.5、2.12–2.13 |
| v0.0.4 | Claude Code 与 Codex 额度 | 2.7–2.8 |
| v0.0.5 | GLM 和统一 CLI | 2.6、2.11 |
| v0.0.6 | Windows 系统托盘、右键菜单、单实例、可选登录自启 | 4.1 |
| v0.0.7 | 后台调度、限流退避、请求合并与本地历史 | 3.1–3.3 |
| v0.0.8 | [原生任务栏额度摘要、告急优先与置顶恢复](docs/summary.md) | 4.2 |
| v0.0.9 | [弹出明细、悬停和快捷操作](docs/panel.md) | 4.3 |
| v0.0.10 | 设置、导入导出与多账号管理，仅切换查看 | 5.2、6.1 |
| v0.0.11 | GitHub Copilot、Cursor、SiliconFlow 接入与核验 | 2.10、2.9、2.4 |
| [v0.0.12 本地集成](docs/reviews/v0.0.12.md) | 预测、告警与[各模型独立的精灵提醒](docs/ai-characters.md) | 5.3–5.5 |
| [v0.0.13 本地集成](docs/reviews/v0.0.13.md) | [任务栏六模式、轮播与活跃检测](docs/summary.md) | 4.4–4.5 |
| **[v0.0.14 本地集成](docs/reviews/v0.0.14.md)** | [额度球、账号仪表盘、历史与重置时间线](docs/summary.md) | 5.1 |
| [v0.0.15 本地集成](docs/reviews/v0.0.15.md) | 额度球、仪表盘与设置精修、[本地预警皮肤](docs/skins.md) | 5.6 |
| [v0.0.16](docs/releases/v0.0.16.md) | 本地 Agent 识别、图形化授权与连接测试 | 10.1 |
| [v0.0.17](docs/releases/v0.0.17.md) | 中转站与自定义只读查询 | 6.2–6.3、10.2 |
| [v0.0.18](docs/releases/v0.0.18.md) | 用量节奏、订阅管理、隐私模式 | 10.3 |
| [v0.0.19](docs/releases/v0.0.19.md) | Token 统计、服务状态、界面与性能优化 | 10.4 |
| [v0.0.20](docs/releases/v0.0.20.md) | 安装包、更新、回滚与分发候选 | 7.1–7.3、10.5 |
| [v0.0.21](docs/releases/v0.0.21.md) | [精灵皮肤中心](docs/skins.md)，八套按需安装、组合下载、本地推荐、预览和移除 | [OpenSpec 任务](openspec/changes/archive/2026-12-28-install-sprite-packs/tasks.md) · [验收记录](docs/reviews/v0.0.21.md) |
| [v0.0.22](docs/releases/v0.0.22.md) | 任务栏用量环内置厂商图标 | [验收记录](docs/reviews/v0.0.22.md) |
| [v0.0.23](docs/releases/v0.0.23.md) | Codex 和 GitHub Copilot 后台监控 | [授权与刷新](docs/reviews/v0.0.23.md) |
| [v0.0.24](docs/releases/v0.0.24.md) | Codex 和 DeepSeek 首次接入、连接提示、多币种余额和提醒 | [OpenSpec 任务](openspec/changes/archive/2026-12-28-improve-codex-deepseek-onboarding/tasks.md) · [验收记录](docs/reviews/v0.0.24.md) |
| [v0.0.25](docs/releases/v0.0.25.md) | 预警和精灵联动 | [OpenSpec 任务](openspec/changes/archive/2026-12-28-harden-alert-delivery/tasks.md) · [验收记录](docs/reviews/v0.0.25.md) |
| [v0.0.26](docs/releases/v0.0.26.md) | 后台监控与启动性能 | [OpenSpec 任务](openspec/changes/archive/2026-12-28-optimize-resident-monitor/tasks.md) · [验收记录](docs/reviews/v0.0.26.md) |
| [v0.0.27](docs/releases/v0.0.27.md) | Windows 11 x64 运行库、安装、跨版升级与回退 | [OpenSpec 任务](openspec/changes/verify-windows-distribution/tasks.md) · [本机验收与范围](docs/reviews/v0.0.27.md) |
| [v0.0.28](docs/releases/v0.0.28.md) | 任务栏、仪表盘、设置与精灵中心的 UI/UX 复审 | [专项任务](openspec/changes/archive/2026-12-28-refine-windows-surfaces/tasks.md) · [验收记录](docs/reviews/v0.0.28.md) · 11.1 |
| [v0.0.29](docs/releases/v0.0.29.md) | [九家接入核验](docs/providers.md)、密钥更新、失败提示和暂停恢复 | [专项任务](openspec/changes/archive/2026-12-28-clarify-provider-access/tasks.md) · [验收记录](docs/reviews/v0.0.29.md) · 11.2 |
| [v0.0.30](docs/releases/v0.0.30.md) | 后台驻留对照、面板与精灵回收、隐私切换和凭据隔离 | [专项任务](openspec/changes/archive/2026-12-28-stabilize-resident-runtime/tasks.md) · [验收记录](docs/reviews/v0.0.30.md) · 11.3 |
| [v0.0.31](docs/releases/v0.0.31.md) | Windows CI、Beta 交付检查与[历史变更归档](docs/reviews/v0.0.31-archive.md) | [专项任务](openspec/changes/verify-release-pipeline/tasks.md) · [验收记录](docs/reviews/v0.0.31.md) · 11.4 |
| [v0.1.0 正式版](docs/releases/v0.1.0.md) | Windows x64、稳定更新、配置与 CLI JSON 契约、Beta 迁移和回退 | [交付进度](openspec/changes/release-windows-stable/tasks.md) · [实测记录](docs/reviews/v0.1.0.md) |
| [v0.1.1 正式版](docs/releases/v0.1.1.md) | 多厂商并排与轮换、任务栏收展、设置页头、精灵提醒去重 | [多厂商展示](openspec/changes/add-taskbar-provider-layouts/tasks.md) · [精灵优先](openspec/changes/prefer-sprite-alerts/tasks.md) |
| [v0.1.2 正式版](docs/releases/v0.1.2.md) | 修复任务栏箭头悬停时用量环消失、仪表盘切换账号时闪回 | [任务栏](openspec/changes/isolate-taskbar-popup-measurement/verification.md) · [仪表盘](openspec/changes/stabilize-dashboard-switching/verification.md) |
| [v0.1.3 正式版](docs/releases/v0.1.3.md) | [Codex OAuth 与商店升级](docs/monitor.md#codex-oauth)、消耗速度、提醒位置、安装并重启 | [OAuth](docs/reviews/codex-oauth.md) · [商店升级](docs/reviews/codex-package-upgrade.md) · [发布验证](docs/reviews/v0.1.3.md) |
| [v0.1.4 正式版](docs/releases/v0.1.4.md) | 检查更新时遇到 API 限流可改用签名清单，保留取消前的结果 | [备用入口](docs/reviews/update-fallback.md) · [异步测试](docs/reviews/async-coverage.md) · [发布验证](docs/reviews/v0.1.4.md) |

## 近期安排

v0.0.25–v0.0.31 为本地里程碑，累计改动合入 v0.1.0。v0.0.27 已完成 Windows 11 本机隔离验证，独立干净系统验收待补。v0.0.28 起按 [MVP 第 11 组](openspec/changes/add-agentmochi-windows-mvp/tasks.md)推进，跨屏 DPI 暂缓，系统实测限 Windows 11。

v0.0.29 复核九家接入。Codex 与 DeepSeek 沿用 v0.0.24 实测结果，五家仅有离线验证，两家来源受阻。实测累计 2/9，维持原门槛。v0.0.30 在 Windows 11 单屏完成同机驻留对照、隐私与资源回收复审。v0.0.31 完成本地 CI 与签名预发布演练，归档 11 个已验收变更。v0.1.0 直接进入正式版。后续由有条件的参与者按服务补充对账记录，跨屏与干净系统继续独立跟踪。

## 验收边界

v0.0.16–24 为 [Windows x64 开发预发布](https://github.com/chukui2005/AgentMochi/releases)。[分发验证](docs/releases/distribution.md)中，保留 v0.0.20 的隔离测试记录。v0.1.4 的升级与回退见[发行验收](docs/reviews/v0.1.4.md)。v0.0.21 仅执行自动化测试和公开附件元数据核对。干净系统验收还未完成。WinGet 清单只做本地验证。

v0.0.6 从通知区域进入，右键提供本地操作和退出。首次启动不联网，自启需主动开启。重复启动和 Explorer 恢复后均只应有一个入口。托盘和任务栏额度摘要分别验收。

v0.0.7 仅对明确授权的账号启用后台采集。手动刷新和后台共用同一账号的限流状态。历史数据库不可写时仍应能查看实时读数。诊断导出只包含允许的字段。

真实账号核验贯穿各版，2.14 独立跟踪前三家。按[核验表](docs/providers.md)累计，原计划以 7 家实测作为覆盖预览、9 家作为完整覆盖目标。经维护者确认，v0.1.0 按已核实范围发布，另行补验其他厂商。模拟测试不计入实测。
