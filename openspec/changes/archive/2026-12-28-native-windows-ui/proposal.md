# Proposal

## Why

通知区把用量图标缩小后，数字与进度环容易挤在一起。现有仪表盘、设置和详情使用不同的绘制方式，需要统一视觉语言，方便用户一眼判断剩余额度。

## What Changes

- 用 Rust 调用 Windows 原生绘图与文字接口，按显示尺寸生成用量球，沿用单击仪表盘与右键菜单。
- 参考 BatteryHub 的紧凑布局和 Syrtis 的浅色层次，统一仪表盘、详情和设置，明确无数据状态。
- 保留旧模式与本地配置，分阶段替换绘制路径，提供图形故障回退。

## Capabilities

### New Capabilities

- `native-quota-presentation` 管理用量球与桌面窗口在缩放、显示状态和渲染降级时的视觉行为。

### Modified Capabilities

无。现有 MVP 尚未归档，本变更沿用其任务栏交互与额度规则。

## Impact

涉及 agentmochi-windows、agentmochi-ui、Windows 绑定、视觉回归测试和用户文档。无需 WebView、前端运行时、网络或存储迁移。
