## Why

v0.0.27 落实 MVP 7.1 在 Windows 11 x64 的分发验收。上版安装检查曾发现静默卸载异常，旧程序还直接导入了 VCRUNTIME140.dll。需要验证升级、回退和卸载在异常环境下能否保住原有数据。

## What Changes

- 发布时使用静态 MSVC 运行库，核对交付程序的架构、导入表和清单。
- 强化安装内容归属、占用和卸载结果的检查。实测便携包、已发布版本和上一版本的升级路径。
- 保存可复验的 Windows 11 校验步骤和本机结果。

## Capabilities

### New Capabilities

- windows-distribution　Windows 11 安装与便携交付

### Modified Capabilities

保持用户现有数据目录和更新签名机制。

## Impact

构建、NSIS、WinGet 清单和验证工具。本轮不测试 Windows 10，不调整支持声明、CI/CD、跨屏 DPI、用户真实安装或线上下载入口。
