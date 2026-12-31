# 开发约定

遵循[贡献指南](CONTRIBUTING.md)。所有改动在独立分支或工作树完成，通过 PR 合入主分支。合并前检查最新差异及 Windows 工作流的 `check` 和 `package` 两项结果。普通 PR 保留现有版本号，发布另行授权。

协作按 [开发与交接规范](docs/agent/collaboration.md) 进行。DSH 负责被派发的实现、测试和修复，Codex 负责 OpenSpec、独立审查、验收和版本管理。以当前明确派发的工作范围为准。

日常从仓库根目录执行 `python -B scripts/check.py`。先看影响范围，跨进程、动态资源与关键写入显式补测。命令、限流和报告见[测试说明](docs/testing.md)。调整流程前先计时查重，之后核对用例、忽略项及失败退出码，不降低门槛。

Windows 上 DSH 交接前用 pwsh 直接执行 `& .\scripts\Test-DshWorkspace.ps1 -Release`，使用独立构建目录。报告失败时提供命令与首个错误。Codex 在常规 target 目录独立复验风险路径。PR 全量与覆盖率由 CI 同轮完成，交接双方不重复跑全量。

从本仓库根目录运行 OpenSpec，依据 openspec/changes 中的当前任务逐项实现和验证。同步更新 CHANGELOG 和对应文档。构建步骤见 [docs/build.md](docs/build.md)。

保持 core 与界面解耦。测试使用临时目录和虚构数据。禁止在配置、日志、错误文本和测试产物中写入真实密钥或会话内容。
