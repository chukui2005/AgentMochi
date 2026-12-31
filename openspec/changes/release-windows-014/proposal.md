# Proposal

## Why

GitHub 限流会让用户难以通过旧版检查更新。v0.1.4 将交付已合并的签名清单备用入口和取消检查修复，并在公开前核对异步测试的覆盖率与打包结果。

## What Changes

- 更新工作区版本、变更记录与用户发行说明，明确旧客户端在限流时如何手动升级。
- 对照 PR 与主分支的用例、覆盖率和打包结果。验证旧版升级、失败还原、两份清单与下载内容的一致性。
- 公开 Windows x64 正式版，验证 GitHub Latest、匿名下载和历史客户端升级入口，再通过独立 PR 切换中英文下载链接。

## Capabilities

### New Capabilities

- `windows-release-verification` 增补稳定版在 API 限流时的分发验收，确保常规检查、备用入口与公开下载指向同一套签名文件。

### Modified Capabilities

无。沿用旧客户端的文件格式与更新公钥。

## Impact

涉及版本清单、发布记录、GitHub Releases 和下载指南。保留主分支保护、现有 CI 和精灵包。验收使用临时配置，不升级开发机的日常安装。
