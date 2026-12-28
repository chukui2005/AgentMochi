## Why

v0.0.23 引入本机程序自动监控，但用户遇到安装位置不在 PATH、保存后没有进入目标账号、余额异常时不清楚下一步等问题。v0.0.24 优先解决 Codex 和 DeepSeek 的首次接入与读数准确性。

## What Changes

- 在不启动候选程序的前提下识别 Codex 桌面版和常见 CLI 安装，保留手动浏览与原有授权检查。
- 两种服务添加成功后选中具体账号，区分单次测试和后台监控。改善失败提示和首次读数反馈。
- 按有效窗口和币种核对用量，防止缺失数据、零余额分项或可用性标志引发误报。
- 按用户实际可用账号，仅 Codex、DeepSeek 进入本轮真实接入验收。其他服务维持兼容，只做离线回归。区分已实测和受限项目，不按模拟数据声称已对账。

## Capabilities

### New Capabilities

- `account-onboarding`：账号添加、程序发现、首次查询和本地授权。

### Modified Capabilities

沿用 `monitor-signed-in-agents` 的后台授权约束。

## Impact

涉及 Windows 设置、CLI 连接服务、额度解析和相关显示与验证文档。延续 Beta 分发策略，不修改 CI/CD、跨屏验收或稳定版门槛。
