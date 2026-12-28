# Proposal

## Why

同时使用订阅和按量付费服务的 Windows 开发者需要在任务中途判断哪家先用完、何时能恢复。分散的账单页面、不同的重置窗口和过期读数让这个判断容易出错。

## What Changes

- 在 Windows 10/11 x64 上常驻托盘和任务栏，以原生 Rust 提供摘要、明细、历史和脚本查询。
- 覆盖[九家服务](../../../docs/providers.md)，区分套餐窗口、积分、余额及单 Key 上限。原计划以 7 家作为覆盖预览、9 家作为完整覆盖目标。v0.1.0 经确认按[实际支持范围](../release-windows-stable/specs/windows-stable-release/spec.md)发布。
- 告急时临时让出置顶位置，恢复后还原。为各家模型设计独立的二次元女性拟人角色（AI 娘），只在额度预警或升级时于屏幕右下角短暂显示对应角色。角色与系统通知可分别关闭。
- 支持多账号只读监控、指定中转站和用户自定义查询。外部账号切换和故障转移留待独立评审。

## Capabilities

### New Capabilities

- `quota-snapshots` 统一刷新、计量、数据时效与服务异常。
- `account-privacy` 管理本地账号、凭据、访问目标与数据清理。
- `taskbar-display` 分配任务栏位置，提供托盘、活跃检测和详情交互。
- `quota-alerts` 计算风险、预测耗尽、控制通知和 AI 娘的状态表现。
- `usage-reporting` 提供历史仪表盘、设置与命令行快照。

## Modified Capabilities

## Impact

从零建立 Windows 客户端及本地配置、历史和 CLI 契约。需要验证九家数据来源、系统显示兼容性和资源预算。无既有代码或规格迁移。禁止代理用户请求、采集会话正文或接入云端遥测。
