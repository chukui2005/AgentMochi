# Spec Delta

## MODIFIED Requirements

### Requirement: Verified refresh and revocation

应用 SHALL 在每次监控读取时核对获准程序、账号和授权。只有同一已授权的 Microsoft Store 版 Codex 可以按下述条件升级程序绑定。

#### Scenario: Program or sign-in changes

- **WHEN** 绑定不可读、程序发生未获准的变化，或读取前后的登录核验失败
- **THEN** 应用 SHALL 暂停自动查询并要求重新授权，不将新用量记给旧账号

#### Scenario: 升级后延续监控

- **WHEN** 原授权仍有效且未暂停，Windows 为当前用户注册了唯一健康、由 Store 签名的同包族 Codex 主包，原安装根、架构和程序相对位置不变且版本严格升高
- **THEN** 到期刷新和立即刷新 SHALL 只使用该注册版本，即使旧目录仍存在或已经移除
- **AND** 只有原登录核验通过、读数成功且授权及配置仍有效时，应用 SHALL 在原授权下保护并保存新路径、摘要和原登录指纹，重启后继续生效

#### Scenario: 更新过程中暂时没有可用包

- **WHEN** 已获准的 Store 安装暂时缺少注册信息或升级中的程序尚不可读
- **THEN** 应用 SHALL 保留原授权与上次读数，按正常间隔重试，不运行其他程序，不把等待记为成功

#### Scenario: 拒绝替换和回退

- **WHEN** 包来源不可信、候选不唯一、架构或根目录不符、版本降低、同版本文件被替换，或程序被重定向
- **THEN** 应用 SHALL 拒绝运行替代程序并要求重新确认
- **AND** 普通文件、npm 和 GitHub Copilot 运行时 SHALL 继续逐次核对获准路径与摘要，不能依靠新发现的同名程序恢复

#### Scenario: Revoke in flight

- **WHEN** 用户在读取期间撤销授权
- **THEN** 应用 SHALL 丢弃响应，移除绑定并停止调度原授权，升级结果不得恢复已撤销的授权

#### Scenario: Throttled provider

- **WHEN** 服务返回限流
- **THEN** 后台监控、立即刷新和重新授权 SHALL 遵守剩余等待时间，升级不绕过限流
