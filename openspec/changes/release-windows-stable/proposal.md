# Proposal

## Why

v0.0.24 是已公开的 Windows Beta，后续七版只做了本机验证。直接更改版本号会让旧客户端拒绝更新，也无法判断已有配置和用量脚本在升级后是否仍可用。

## What Changes

- 准备 v0.1.0 Windows x64 正式版，统一客户端、安装程序、WinGet 本地清单和发布说明。
- 正式客户端只用已签名的稳定版本。为仍在使用旧 Beta 的用户保留同一批安装包的兼容签名清单。
- 用公开 Beta 和上一版本实测配置、状态输出、升级与回退。保留真实覆盖、环境限制和发布决定。
- 本机验收与公开发布分开记录。仅按本次确认的范围上传和切换下载入口。

## Capabilities

### New Capabilities

- `windows-stable-release`：规定稳定通道、跨版本兼容和公开交付的验收方法。

### Modified Capabilities

无。

## Impact

涉及 core、adapters、设置页、打包工具、兼容测试与发布文档。不变更真实账号、监控授权、精灵包或系统设置。
