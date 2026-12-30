# Spec Delta

## ADDED Requirements

### Requirement: 只读查询 Codex OAuth 用量

应用 SHALL 在用户明确授权后只读使用当前本机 Codex 文件登录。用量只发送到固定的 ChatGPT 用量接口，登录文件由 Codex 管理。

#### Scenario: 最小查询范围

- **WHEN** 当前会话具备有效访问令牌和可核验的登录归属
- **THEN** 应用 SHALL 通过 HTTPS 向 `https://chatgpt.com/backend-api/wham/usage` 发送只读请求，携带该访问令牌及工作区标识，拒绝重定向
- **AND** 应用 SHALL NOT 启动 Codex 程序、请求令牌续期、写入登录文件、保存令牌或将凭据、原始响应、身份标识写入诊断或界面

#### Scenario: 无法使用的登录

- **WHEN** 文件缺失、越界、内容损坏、仅有 API 密钥、令牌过期或无法确定用户及工作区
- **THEN** 应用 SHALL 拒绝使用该登录查询用量，明确反馈恢复方法，不访问系统凭据库或其他来源

#### Scenario: 额度数据

- **WHEN** 用量接口返回有效窗口、重置时间或附加积分
- **THEN** 应用 SHALL 保留各窗口的时长、已用比例和重置时间，将积分单列，正确区分有效零值和缺失值
- **AND** 失败响应、无有效数据以及无法解析的响应 SHALL NOT 生成耗尽警报或成功记录
