# 系统时间回拨验收

Windows 11 x64。对应 [PR #12 的评审](https://github.com/chukui2005/AgentMochi/pull/12#pullrequestreview-6549984060)和[验收规格](../../openspec/changes/handle-clock-rollback/specs/provider-access/spec.md)。时间全部来自测试时钟，使用临时目录、虚构账号和离线样本。未修改系统时间或查询真实服务。

| 输入 | 预期与复测结果 |
| --- | --- |
| 采样 1000 秒，刷新周期 180 秒 | 状态与摘要在 999、1000、1360、1361 秒依次过期、新鲜、新鲜、过期，保留 Claude 78% 和 DeepSeek ¥25 |
| 999 秒首次到期读取 1000 秒的样本 | 修复前结果为错误，失败次数 1，计划在 1198 秒重试。修复后等待到 1179 秒，失败次数为 0，不产生错误快照或诊断 |
| 时钟恢复到 1000 秒 | 直接查看恢复正常。后台按原定时间再读，不额外触发查询 |
| 读到一半回拨或恢复 | 读取前后任一时间早于采样均等待，保留旧成功快照和成功时间 |
| 1360 秒开始，1361 秒完成 | 修复前误记成功，复测计入过期失败。随后再遇到回拨，既有失败次数保持为 1，最近成功时间和快照内容不变 |
| 真正过期或损坏 | 继续按失败退避。手动刷新未来样本保留过期状态且不记录服务失败 |

在仓库根目录运行 `cargo test --locked -p agentmochi-cli --test monitor_background --test summary --test records_cli --test refresh_status --test claude_quota` 可复测。格式、Clippy、完整工作区测试和打包脚本均通过。未改变已有调度的到期时间或乱序保护。
