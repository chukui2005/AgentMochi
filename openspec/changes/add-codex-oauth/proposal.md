# Proposal

## Why

通过程序读取 Codex 额度需要定位并启动本机程序。用户希望沿用已有 ChatGPT 登录，在程序更新、路径变化或程序未运行时也可查询。参考 [CodexBar 的 OAuth 读取方式](https://github.com/steipete/CodexBar/blob/main/docs/codex-oauth.md)，给本机采用文件存储的用户提供一条可选路径。

## What Changes

- 设置中的 Codex 连接增加 OAuth 来源。现有程序授权和新建账号的默认方式保持不变。单次查看和持续监控分别确认，仅在授权范围内读取。
- 向固定的 ChatGPT 用量接口查询额度窗口和积分。使用现有任务栏、仪表盘、历史和提醒逻辑。登录变更、授权撤销、会话过期和限流均有对应处理。
- 登录和令牌续期仍由 Codex 管理。范围不含注册 OAuth 客户端、收集密钥、读取浏览器或系统凭据库、写回登录文件、切换登录或发布新版本。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `account-onboarding` 增加 Codex 来源选择、显式授权和恢复指引。
- `provider-access` 增加只读的 Codex OAuth 查询及用量解析。
- `runtime-monitoring` 区分程序和 OAuth 授权，按来源核对账号与更新监控状态。

## Impact

涉及 Rust 适配器、授权和调度、Windows 设置、中英文文案及使用文档。使用已有 HTTP 客户端、当前 Windows 用户保护和虚构测试数据。接口属于 Codex 客户端内部用量接口，格式变化时需更新适配器。
