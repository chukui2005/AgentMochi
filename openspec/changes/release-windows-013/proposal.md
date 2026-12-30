# Proposal

## Why

用户已明确要求在 Codex OAuth 完成并通过 CI 后发布正式版。上一正式版为 v0.1.2。用户需要能从旧安装升级，保留现有设置和账号，并能分辨 OAuth 的验证范围。

## What Changes

- 将 Windows x64 工作区及五个本地包的版本统一到 0.1.3。说明此次新增的 Codex 连接、仪表盘、提醒和升级改进，以及已有监控如何继续使用。
- 在隔离目录验证安装、升级、回退、便携使用与旧客户端兼容性。只从经审查和 Windows 检查的主分支合并提交生成正式包并签署两份更新清单。
- 核对标签、草稿、八项附件后公开为 GitHub Latest。验证匿名下载与原有更新入口后，通过独立 PR 更新中英文首页和用户指南。

## Capabilities

### New Capabilities

- `windows-release-verification` 描述本次从用户可见的授权兼容性到正式版下载和旧版更新的验收。

### Modified Capabilities

无。沿用现有稳定版和旧版更新格式。

## Impact

影响版本清单、发行说明、下载入口以及 GitHub Release。保持原公钥、稳定通道、CI 工作流和精灵包发布位置。无需访问本机登录或改动当前安装。
