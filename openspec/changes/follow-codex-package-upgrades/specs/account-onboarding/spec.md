# Spec Delta

## MODIFIED Requirements

### Requirement: Local Codex discovery

AgentMochi SHALL 提供本机 Codex 程序建议。发现阶段不得读取凭据、启动候选程序或授予监控权限。

#### Scenario: Desktop package outside PATH

- **WHEN** 可在进程 PATH 之外定位本机 Codex
- **THEN** 连接页 SHALL 提供有效的本机程序供用户核对，并保留手动浏览入口

#### Scenario: Existing authorization

- **WHEN** 自动检测在程序更新后发现了一个新程序
- **THEN** 发现结果 SHALL NOT 替换已批准的程序
- **AND** 只有监控读取按已授权 Store 版 Codex 的升级规则核验通过后才能保存新版本，其他程序变更仍需明确重新授权

#### Scenario: 确认监控和读取已授权程序

- **WHEN** 用户在中英文设置页确认开启 Codex 后台监控
- **THEN** 连接页 SHALL 说明同一安装的 Store 版升级可在核验后继续监控
- **AND** 用户在已打开的窗口点「立即刷新」时 SHALL 沿用该窗口确认的授权，由服务核对实际程序。原授权已撤销或重建时不执行，升级中暂不可用时提示等待
