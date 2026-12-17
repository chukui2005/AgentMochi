# Spec Delta

## Purpose

让用户看懂不同服务的剩余资源和重置时间。保留计量单位、账号归属及成功采样时间，在网络或授权异常时仍能分辨哪些数据可以信赖。

## ADDED Requirements

### Requirement: 分别计量各类资源

系统 SHALL 按服务、账号和指标保存最新有效值，区分周期、币种、积分和限额范围。仅在已知总量或已用比例时换算剩余百分比。

#### Scenario: 两个周期

- **WHEN** 短周期已用 63%，周已用 88%
- **THEN** 摘要显示剩余 12%，详情分别显示 37%、12% 及各自重置时间

#### Scenario: 限额并非余额

- **WHEN** 仅返回某个 Key 的可用额度 4.20 USD
- **THEN** 标注 Key 限额，账户余额显示未知

#### Scenario: 缺值

- **WHEN** 某窗口缺少用量，另一个有效
- **THEN** 保留有效窗口，缺值显示未知且不触发耗尽

### Requirement: 刷新与隔离

系统 SHALL 独立刷新启用的账号，默认每 3 分钟一次，可调整或手动刷新。区分 ok、needs_auth、error、unsupported。失败时标注旧值与时间，超过两个轮询周期无成功数据也视为过期。

#### Scenario: 限流

- **WHEN** A 收到 429 并要求等待 600 秒
- **THEN** 等待期内不重试 A，B 正常刷新，A 旧值不参与预测或额度告警

#### Scenario: 授权失效

- **WHEN** 曾成功的账号被明确拒绝授权
- **THEN** 显示 needs_auth 和重新登录指引，停止自动重试直至用户重新验证

#### Scenario: 乱序响应

- **WHEN** 较早请求晚于新快照到达
- **THEN** 保留新快照，拒绝回写旧值

### Requirement: 扩展查询

系统 SHALL 支持 New API、Sub2API、One API 及用户配置的 HTTPS GET、请求头和 JSON 路径映射，允许预览单位和值后保存。

#### Scenario: 映射错误

- **WHEN** 路径指向对象而非数值
- **THEN** 指出字段类型错误，不写入成功快照

#### Scenario: 无法识别

- **WHEN** 站点类型未识别
- **THEN** 显示 unsupported 并提供手动映射入口
