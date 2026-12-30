# Proposal

## Why

Microsoft Store 版 Codex 每次升级都会换到带版本号的目录。现有监控固定路径和摘要，正常升级也会让用户失去后台刷新，需要再次授权。

## What Changes

- 仅对已授权、未暂停的 Store 版 Codex，在同一安装位置核验 Windows 注册包、版本、架构、程序和原登录后延续监控。
- 区分升级期间短暂不可用与无法信任的变更。未核实前不运行替代程序，不把新账号读数记给原账号。
- 设置页说明升级行为。「立即刷新」沿用当前授权，旧窗口不能跨越撤销和重新授权。
- 复核其它接入，继续限制没有可信升级来源的程序。一次查询、自动发现和安装升级均不能创建授权。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `runtime-monitoring` 允许同一个已授权的 Store 版 Codex 经验证升级，保留撤销、身份检查和限流约束。
- `account-onboarding` 区分发现建议与已授权安装的版本更新，明确设置页的授权和手动刷新行为。

## Impact

涉及 Windows 注册包读取、CLI 监控与连接服务、设置页和接入文档。复用现有 Windows 依赖和加密绑定格式，不调整版本号、更新渠道或发布流程。
