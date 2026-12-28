## Why

用量球应在使用 Codex 或 GitHub Copilot 时持续显示最近的额度。v0.0.22 及以前的连接页只允许两者单次查询，容易让用户把测试成功误认为后台正在监控。项目首页还混入了开发计划和内部核验进度。

## What Changes

- 在「连接与授权」独立开启、立即刷新和关闭已经登录的 Codex 或 Copilot。旧用户的单次测试不会产生后台授权。
- 账号和已确认程序持续匹配时更新快照、历史、仪表盘及预警。Codex 的附加积分不再压过订阅窗口，ChatGPT 精灵可配合自动监控触发。
- 中英文首页聚焦用量球、精灵、仪表盘和上手步骤，工程说明留在文档目录。
- 本变更自 v0.0.23 起取代早期 MVP 和精灵安装变更中 Codex 仅手动、Copilot 不保存监控授权、ChatGPT 精灵仅预览的限制。旧版本验收记录保留。

## Capabilities

### New Capabilities

- `runtime-monitoring`：用户授权后，通过受信任的本机登录程序重复查询额度。

### Modified Capabilities

无已归档基础规格需要覆盖。

## Impact

Windows 设置、账号调度、Codex app-server、Copilot SDK、读数消费端与用户文档。复用已有 DPAPI、ring 和本机数据库。无需新驻留进程，不包含第三方运行时，不读取登录文件，不改变其他服务的认证方式。
