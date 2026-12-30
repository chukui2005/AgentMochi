# Spec Delta

## Purpose

让 Windows 开发者用一条命令获得与改动相关的测试反馈。让维护者在合并前能核对每项验证的执行结果、耗时和覆盖范围，确保提速过程不会遗漏现有检查。

## ADDED Requirements

### Requirement: Local impact selection

日常命令 SHALL 识别分支、暂存区、未暂存和未跟踪改动，选择相关测试和受影响的依赖方，合并显式补测并说明范围。影响不明时应扩大范围或返回失败。

#### Scenario: Changes and extra tests

- **WHEN** 只改一个集成测试并追加另一个测试，或重复指定同一测试
- **THEN** 每个目标和特性下的相关用例执行一次，无关包的测试不执行，指定的用例不存在时返回非零

#### Scenario: Implicit dependencies

- **WHEN** 改动影响子进程、动态加载资源、共享代码、数据库或关键写入
- **THEN** 纳入对应消费方或额外回归测试，无法安全缩小范围时明确提示

### Requirement: Bounded execution

测试入口 SHALL 并行独立静态检查，限制单元测试并发，隔离真实数据库、桌面、Git 及同类重型操作。同一轮复用兼容的构建产物。

#### Scenario: Mixed workloads

- **WHEN** 一轮包含单元测试和共享资源测试
- **THEN** 重型用例按配置限流，使用独立临时数据，不影响用户配置，输出分项耗时和测试结果

### Requirement: Complete pull request validation

每个 PR 版本 SHALL 只有一轮全量测试，使用这轮结果合并覆盖率并检查既有阈值。保留现有忽略项、文档测试、文字图标特性、Python 测试、规格与未签名 Windows 候选包检查。

#### Scenario: Pull request update

- **WHEN** 向已开 PR 的分支推送新提交
- **THEN** 不额外触发同一版本的分支全量作业，能核对用例清单及覆盖率，不触发签名或发布

#### Scenario: Missing or failing checks

- **WHEN** 用例漏跑、子进程失败、报告缺失、未达到已配置门槛或候选验证失败
- **THEN** 验证失败且主分支不允许合并，修复后按最新提交重新判断
