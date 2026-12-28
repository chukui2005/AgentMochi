# Proposal

## Why

现有 Windows CI 只验证测试和普通 Release 编译，缺少实际分发构建、包内版本、校验清单和 Beta 发布前检查。v0.0.31 对应 MVP 11.4，也需要把已验收的历史变更变成可查阅的主规格。

## What Changes

- 将 Windows 持续集成与本机分发脚本对齐，验证构建、候选包、下载清单及说明，保持默认只读。
- 提供可离线演练的预发布流程，区分候选、已签名草稿与获准发布的 Beta。拒绝错误版本、缺失附件、错误标签和未授权发布。
- 核对前序变更的依赖和证据，归档确认过的完整项目，检查文档链接并列出未关闭工作。

## Capabilities

### New Capabilities

- `windows-prerelease` 定义 Windows 候选包校验和受控 Beta 交付。

### Modified Capabilities

无。

## Impact

涉及 GitHub Actions、打包与验收脚本、版本说明及 OpenSpec。保留本机签名和现有更新协议。本次不使用生产密钥、不推送、不创建远端标签或发行记录。
