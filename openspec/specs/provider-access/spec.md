# provider-access Specification

## Purpose

让用户知道每个服务实际读取什么、缺少哪一步授权，以及失败后该如何恢复。接入能力、真实账号核对与发布门槛分别记录，避免从离线样本推断真实可用。

## Requirements

### Requirement: Explain access per provider
设置 SHALL 对九家服务区分密钥、本机登录、主动转发与仅本地记录，说明读数范围。

#### Scenario: Local account only
- **WHEN** 用户选择 Cursor 或 SiliconFlow
- **THEN** 说明当前不能自动查询的原因，不索取密钥，添加成功后不引导开启监控

#### Scenario: Supported access
- **WHEN** 用户查看其余七家任一账号的连接
- **THEN** 展示该服务的只读范围及所需操作，单次查询与自动监控分别授权

### Requirement: Protect monitoring consent
系统 SHALL 保持授权失效后的暂停直至用户显式重新授权，保留限流等待并提供撤销入口。

#### Scenario: Test after unauthorized response
- **WHEN** 已开启的密钥监控因授权失效暂停，用户单次测试成功、失败或被限流
- **THEN** 连接页仍显示需重新授权，调度器不自动恢复；重新授权不能提前绕过限流

#### Scenario: Replace a key while paused
- **WHEN** 用户在监控已暂停的密钥账号上显式保存新密钥
- **THEN** 仅在本机加密保存，不查询或恢复监控，活动监控期间拒绝覆盖

### Requirement: Reject misleading readings
接入层 SHALL 区分明确失败、无有效读数与有效零值，失败提示给出下一步并避免泄露响应或凭据。

#### Scenario: Provider returns an error with placeholder data
- **WHEN** 业务错误和占位零余额同时返回，或本机程序只返回空窗口
- **THEN** 不以该响应产生耗尽读数，显示失败原因或无有效读数

#### Scenario: Actual zero
- **WHEN** 来源明确报告合法的零余额或零剩余
- **THEN** 保留零值及其适用范围

### Requirement: Record verification evidence
核验表 SHALL 分别记录九家来源、授权、失败恢复、实测、离线覆盖与阻塞依据。

#### Scenario: Coverage decision
- **WHEN** 只有两家有真实账号记录
- **THEN** 未实测项不计入覆盖预览或稳定门槛，本地开发 Beta 独立标识
