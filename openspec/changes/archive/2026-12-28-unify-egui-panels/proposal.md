# Proposal
## Why
设置与账号详情仍使用不同的 Win32 子控件。用户希望它们共享中性灰白的紧凑布局和键盘交互。
## What Changes
- 用 egui 绘制两窗，侧栏导航、分组表单和可滚动的账号阅读区共用视觉规范。
- 保留设置校验、托盘请求、换肤流程和仪表盘主渲染路径。
## Capabilities
### New Capabilities
- `panel-navigation` 统一双栏面板的编辑、选择和降级体验。
### Modified Capabilities
无。
## Impact
涉及 agentmochi-ui、agentmochi-windows 与说明文档。配置格式不变。
