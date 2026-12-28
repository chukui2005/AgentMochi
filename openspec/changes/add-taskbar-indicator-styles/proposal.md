## Why

用量环适合空间紧张的任务栏。只有余额的服务没有可靠的比例，用户希望直接读到金额，也希望在不同外观之间直观选择。

## What Changes

- 单个主屏原生子窗口提供用量环、单行、进度条。保留原账号选择、提醒和唯一通知区回退。
- 在任务栏设置用等宽可视化卡片选择样式。保存后生效，切页保留草稿。
- 旧版偏好默认用量环。余额没有分母时省略进度线，空间不足时暂时使用用量环。

## Capabilities

### New Capabilities

- `taskbar-indicator-styles` 三种外观的配置、呈现、降级和设置交互。

### Modified Capabilities

- 当前任务栏外观以[三种样式规格](specs/taskbar-indicator-styles/spec.md)为准。它取代此前[单一用量环](../simplify-ring-and-tool-windows/specs/ring-only-desktop/spec.md)的外观限制及[任务栏静态示例](../simplify-ring-and-tool-windows/specs/panel-navigation/spec.md)。[主屏入口与服务排序](../add-agentmochi-windows-mvp/specs/taskbar-display/spec.md)仍适用，用量环是默认和窄空间下的样式。合并规格时保留原来的账号排序与窗口行为，旧多格模式继续停用。

## Impact

核心偏好、设置表单与持久化、Windows 任务栏测量与绘制、设置页面、文档和回归测试。无需新依赖，不改发布流程。
