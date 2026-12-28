# Spec Delta

## Purpose

使 Windows 构建和 Beta 交付可重复检查。发布授权独立于测试和构建。

## ADDED Requirements

### Requirement: Reproducible Windows candidates

Windows 持续集成 SHALL 使用锁定依赖、静态运行库和可重复的包内容检查，缺失或不匹配时停止。

#### Scenario: Read-only validation

- **WHEN** 发生推送、拉取请求或手动校验
- **THEN** 校验代码、规格、文档和分发构建，不改写 Git 标签或发行记录，不使用签名密钥

#### Scenario: Invalid candidate

- **WHEN** 版本、校验和、包内程序、说明或 WinGet 清单不匹配，或目录中有清单外内容
- **THEN** 拒绝分发候选包，不进入上传步骤

### Requirement: Explicit Beta promotion

预发布流程 SHALL 默认离线，公开操作必须具备单独授权、对应版本的签名产物和正确的远端目标。

#### Scenario: Authorized draft and release

- **WHEN** 维护者明确选择草稿或发布，标签指向已审查提交，签名和附件核验通过
- **THEN** 先创建非公开 Beta 草稿，公开前另行确认草稿和附件，保留预发布标识，不置为正式最新版

#### Scenario: Wrong inputs

- **WHEN** 缺少签名、目标有误、附件被替换、已有公开版本或授权范围不足
- **THEN** 不发布、不覆盖和删除已有资产，返回错误

### Requirement: Traceable decisions

归档 SHALL 保留验收依据和剩余任务，能从文档定位历史任务与现行规格。

#### Scenario: Incomplete acceptance

- **WHEN** 变更仍有未确认的系统或硬件验收
- **THEN** 保留活动变更，列明未完成范围，不因批量归档更改状态
