# Spec Delta

## Purpose

让维护者能从同一轮 Windows 测试中核对原有用例和覆盖率统计，追踪异步分支变化，并能在不同处理器调度条件下重复验证等待、完成及关闭行为。

## ADDED Requirements

### Requirement: Reproducible asynchronous checks

异步测试 SHALL 明确验证连接、更新及监控停止过程中涉及的关键状态，且不得依靠延时碰巧进入目标分支。

#### Scenario: Different worker scheduling

- **WHEN** 在隔离环境改变测试进程的可用核数或执行次序
- **THEN** 测试仍验证任务等待、结果处理和关闭行为，保留原断言和失败传播

### Requirement: Traceable Rust line coverage

Windows 覆盖率报告 SHALL 能定位到仓库相对路径及源码行号，保持原 LLVM 文件和整体统计口径。

#### Scenario: Compare two matching source trees

- **WHEN** 比较同一份源码和同一工具链的两次报告
- **THEN** 可结合用例清单区分执行范围与分支变化，且生成定位信息无需重复运行测试或公开本机绝对路径

#### Scenario: Shared target directory

- **WHEN** 两份源码共用一个 Cargo 目标目录并交替采集覆盖率
- **THEN** 已编译的工作区包指向本次源码路径，同一工作树再次检查可复用本树的产物
