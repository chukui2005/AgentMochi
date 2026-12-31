# Proposal

## Why

同一份源码在 PR #18 和合并后的 Windows 检查中执行了相同用例，Rust 覆盖数相差 17 行。已有文件级汇总无法说明究竟是哪段异步逻辑发生变化。

## What Changes

- 通过可控的等待、返回和退出顺序验证设置窗口及监控线程，明确断言各阶段结果。
- 在原有覆盖率汇总旁保留可比较的源代码行信息，方便区分漏测和调度差异。保留原来的执行清单、限流、统计口径与失败条件。
- 隔离不同工作树的覆盖率构建，避免共享 Cargo 目录时把另一份源码的路径带入报告。

## Capabilities

### New Capabilities

- `windows-validation` 补充 Windows 覆盖率报告的定位能力和异步用例的验收要求。

### Modified Capabilities

无。

## Impact

涉及 Windows 与 CLI 测试、覆盖率报告、验收记录。仅使用隔离数据，不读取真实账号或触发实际安装。
