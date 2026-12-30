# Spec Delta

## ADDED Requirements

### Requirement: 用户按需选择 Codex OAuth

设置页 SHALL 仅为 Codex 提供本机程序和 OAuth 两种连接方式。程序仍是默认选项。每个来源的单次测试和自动监控必须分别确认。

#### Scenario: 选择来源和取消

- **WHEN** 用户打开连接页、选择 OAuth、切换账号或取消确认
- **THEN** 应用 SHALL NOT 读取 OAuth 登录文件、发起用量请求或创建授权
- **AND** OAuth 模式无需填写程序路径，中文和英文均说明登录来源、读取范围和登录失效后的操作

#### Scenario: 单次查看

- **WHEN** 用户明确确认通过 OAuth 测试当前 Codex 账号
- **THEN** 应用 SHALL 仅尝试本次查询，在当前会话展示通过校验的读数，不创建自动监控或持久化该读数

#### Scenario: 已选来源

- **WHEN** 有效的程序或 OAuth 授权已经存在
- **THEN** 连接页 SHALL 显示实际授权的来源，立即刷新沿用该授权，变更来源需先撤销并重新确认
- **AND** 登录不可用时 SHALL 提示在 Codex 中更新登录或改用程序方式，不得自动切换
