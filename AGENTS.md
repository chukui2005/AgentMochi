# 开发约定

协作按 [开发与交接规范](docs/agent/collaboration.md) 进行。DSH 负责被派发的实现、测试和修复，Codex 负责 OpenSpec、独立审查、验收和版本管理。以当前明确派发的工作范围为准。

Windows 上 DSH 交接前用 pwsh 直接执行 `& .\scripts\Test-DshWorkspace.ps1 -Release`，使用独立构建目录。报告失败时提供命令与首个错误。Codex 在常规 target 目录独立复验。

从本仓库根目录运行 OpenSpec，依据 openspec/changes 中的当前任务逐项实现和验证。同步更新 CHANGELOG 和对应文档。构建步骤见 [docs/build.md](docs/build.md)。

保持 core 与界面解耦。测试使用临时目录和虚构数据。禁止在配置、日志、错误文本和测试产物中写入真实密钥或会话内容。
