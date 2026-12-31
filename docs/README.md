# AgentMochi 文档 · Documentation

[中文首页](../README.zh-CN.md) · [English home](../README.md) · [Quick start in English](getting-started.md) · [Windows x64 downloads](https://github.com/chukui2005/AgentMochi/releases/latest)

**Windows x64 正式版 · Stable**

第一次使用请看[图文上手指南](getting-started.zh-CN.md)。这里把当前操作说明、提供商核验、版本记录和早期设计分开，便于按问题查找。

## 使用 AgentMochi

| 我想做什么 | 对应说明 |
| --- | --- |
| 安装、校验下载文件、更新或回退 | [首次使用](getting-started.zh-CN.md) · [分发与校验](releases/distribution.md) |
| 添加第一个账号、测试连接、开启后台查询 | [连接服务](getting-started.zh-CN.md#连接服务) · [设置与账号管理](settings.md) · [后台采集与历史](monitor.md) |
| 看懂任务栏图标、开启登录自启 | [任务栏样式和读数](summary.md) · [托盘、自动隐藏与自启](tray.md) |
| 看趋势、核对账号、处理提醒 | [账号详情](panel.md) · [风险与提醒](alerts.md) · [订阅和隐私模式](releases/v0.0.18.md) |
| 统计 Token、查看服务状态 | [导入日报](getting-started.zh-CN.md#查看每日-token-用量) · [统计口径与格式](releases/v0.0.19.md) |
| 管理本机数据和素材 | [配置与凭据](local-data.md) · [精灵提醒](characters.md) · [精灵皮肤中心与本地导入](skins.md) |

## 服务来源与限制

[九家服务核验表](providers.md)区分已实现的查询路径、真实账号对账和仍无可信来源的服务。中转站与导入的用量报告单独统计。以下为技术说明，图形界面操作请先看[连接服务](getting-started.zh-CN.md#连接服务)。

- [Claude Code 状态栏桥接和 Codex](quota.md) · [Codex OAuth](getting-started.zh-CN.md#codex-oauth) · [GitHub Copilot](copilot.md)
- [DeepSeek、Kimi、OpenRouter](balance.md) · [智谱 GLM 与 CLI](cli.md)
- [New API、One API、Sub2API 和自定义站点](releases/v0.0.17.md) · [接口调研记录](provider-research.md)

## 版本与验收 · Releases

| 版本 | 变化 | 验收范围 |
| --- | --- | --- |
| [v0.1.5](releases/v0.1.5.md) | 后台准备更新、任务栏账号多选、提醒优化 · Background updates and account selection | [更新与回退](releases/distribution.md) · [更新验收](reviews/ready-update.md) |
| [v0.1.4](releases/v0.1.4.md) | 更新检查限流时自动切换到 GitHub Releases · Update checks during GitHub API rate limits | [更新说明](releases/distribution.md) · [发行验证](reviews/v0.1.4.md) |
| [v0.1.3](releases/v0.1.3.md) | Codex OAuth、提醒位置、消耗速度、安装并重启 · Codex OAuth, alert placement and updates | [OAuth](reviews/codex-oauth.md) · [发行验证](reviews/v0.1.3.md) |
| [v0.1.2](releases/v0.1.2.md) | 隐藏图标悬停与仪表盘切页修复 · Taskbar and dashboard fixes | [任务栏](../openspec/changes/isolate-taskbar-popup-measurement/verification.md) · [仪表盘](../openspec/changes/stabilize-dashboard-switching/verification.md) |
| [v0.1.1](releases/v0.1.1.md) | 多厂商任务栏与精灵预警去重 · Taskbar layouts and sprite alerts | [多厂商](reviews/taskbar-provider-layouts.md) · [精灵提醒](../openspec/changes/prefer-sprite-alerts/verification.md) |
| [v0.1.0](releases/v0.1.0.md) | 正式版、Beta 迁移与稳定更新 · Stable release | [契约、安装和升级](reviews/v0.1.0.md) |
| [v0.0.24 Beta](releases/v0.0.24.md) | Codex 与 DeepSeek 快速接入 · Easier setup | [接入与余额检查](reviews/v0.0.24.md) |
| [v0.0.23 Beta](releases/v0.0.23.md) | Codex 与 GitHub Copilot 自动监控 · Automatic monitoring | [授权、预警与打包检查](reviews/v0.0.23.md) |
| [v0.0.22](releases/v0.0.22.md) | 任务栏厂商图标 · Provider icons | [九个图标、Codex 手动查询及包校验](reviews/v0.0.22.md) |
| [v0.0.21](releases/v0.0.21.md) | 精灵皮肤中心 · Optional sprite packs | [八套动画、自动化验收与发布清单](reviews/v0.0.21.md) |
| [v0.0.20](releases/v0.0.20.md) | 安装、更新与回退 · Setup and updates | 当前用户安装与便携包，干净系统验收待完成 |
| [v0.0.19](releases/v0.0.19.md) | Token 统计与服务状态 · Usage reports | 本地日报、单次站点查询和状态页入口 |
| [v0.0.18](releases/v0.0.18.md) | 用量节奏、订阅与隐私 · Pace, plans and privacy | 本机订阅记录，按币种核算 |
| [v0.0.17](releases/v0.0.17.md) | 中转站与自定义查询 · Relays | 对指定站点手动发起只读查询 |
| [v0.0.16](releases/v0.0.16.md) | 连接与授权 · Connections | 本机识别、单次测试、独立后台授权 |

v0.0.16–24 为预发布。v0.0.25–31 的改动累计进入 v0.1.0，服务实测范围见[核验表](providers.md)。已发布版本、下一步计划和测试证据分别见[版本记录](../CHANGELOG.md)、[路线图](../ROADMAP.md)和[发布验收表](acceptance.md)。

## 开发与维护 · Development

- [贡献指南](../CONTRIBUTING.md) · [PR 模板](../.github/PULL_REQUEST_TEMPLATE.md) · [主分支保护规则](https://github.com/chukui2005/AgentMochi/rules/30695112)

- [当前规格](../openspec/specs/) · [历史变更和待验收项](reviews/v0.0.31-archive.md) · [Windows CI 和 Beta 交付检查](reviews/v0.0.31.md)

- [Windows 构建](build.md) · [本地检查与 PR 验收](testing.md) · [打包与更新清单](../packaging/README.md) · [第三方依赖](licenses.md) · [许可证](../LICENSE)
- [界面规范](../DESIGN.md) · [OpenSpec 开发任务](../openspec/changes/add-agentmochi-windows-mvp/tasks.md) · [开发交接](agent/collaboration.md)
- [产品评审稿](product-review.md) · [原始需求简报](agentmochi-requirements.md) · [角色设计与素材边界](ai-characters.md) · [历次评审记录](reviews/)

早期设计和历史截图用于解释当时的选择。当前公开包的入口、服务范围与素材以本版使用指南和发布说明为准。
