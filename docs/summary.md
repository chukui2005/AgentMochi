# 任务栏额度摘要

使用 `agentmochi tray` 启动托盘。主屏任务栏旁的原生工具窗显示本地读数，不需要打开终端查看每一次变化。摘要不授予后台查询权限。需要自动更新时，按[后台采集指南](monitor.md)单独授权。

## 让两家常用服务优先显示

假设已配置 Kimi、DeepSeek 和 Claude Code。在可执行文件所在目录打开 PowerShell，运行以下命令。

```powershell
.\agentmochi.exe summary slots 2
.\agentmochi.exe summary pins kimi deepseek
Start-Process -FilePath .\agentmochi.exe -ArgumentList tray -WindowStyle Hidden
```

| 情况 | 第一格 | 第二格 | 折叠 |
| --- | --- | --- | --- |
| 三家读数正常 | Kimi | DeepSeek | +1 |
| Claude Code 只剩 0.4% | Claude Code <1% | Kimi | +1 |
| 新读数确认恢复 | Kimi | DeepSeek | +1 |

告急只改变当前显示顺序。多项告急时，第一格按**账号**合并。同一账号的多个窗口只算一次。若 A 的两个账号和 B 的一个账号告急，另外有 C、D、E 三家正常，三格显示「3 个告急」、C、D 和 `+1`。折叠数只算未出现的**服务**，A 和 B 都已在第一格中。

## 调整显示

| 命令 | 作用 |
| --- | --- |
| `agentmochi summary slots 3` | 恢复默认三格，也可选两格 |
| `agentmochi summary pins deepseek kimi` | 调整两家服务的顺序，使用服务标识 |
| `agentmochi summary pins` | 清空置顶 |
| `agentmochi summary urgent off` | 关闭告急抢位，保留原顺序 |
| `agentmochi summary urgent on` | 恢复默认告急优先 |
| `agentmochi summary hide` | 隐藏读数，保留托盘和已授权的后台采集 |
| `agentmochi summary show` | 再次显示 |

共享屏幕前建议隐藏摘要。要核对各账号的本地数据，可运行 `agentmochi status --json`。输出可能包含账号别名。悬停、左键明细和右键快捷操作见[账号明细](panel.md)。

## 读数与位置

- 摘要只列已启用账号。没有这类账号时只显示托盘。标记 KM、DS、CL、OR、GL、CX 分别对应 Kimi、DeepSeek、Claude Code、OpenRouter、GLM 和 Codex。摘要不显示别名。
- Claude Code 在未重置的窗口中选剩余最低的一项。OpenRouter 有明确正上限时显示 Key 剩余百分比。DeepSeek 和 Kimi 显示带币种的金额，保留两位有效数字。GLM 的百分比含义尚待实测，Codex 的手动结果未持久化，两者当前显示「未知」。
- 剩余不超过 20% 时警告，不超过 5% 时紧急，零或负值表示耗尽。按原值判断后再取整。大于 50% 的进度条为绿，20% 到 50% 为黄，低于 20% 为红。无分母的金额只在非正时告急。
- v0.0.12 起摘要与明细、Toast、AI 娘共用同一风险判定：阈值可在设置中配置，金额按币种处理；订阅达到三个连续样本后若预计严格早于重置耗尽会提示紧急（预测慌张），七日余额预计不足三天提示警告。估算依据、原始值、重置时间和无法估算原因在明细中展示，见[风险与提醒](alerts.md)。
- `!` 表示告急，`?` 表示旧读数。授权曾有效又失效时显示「!授权失效」。没有有效数据时不推算余额。默认显示偏好保存在 `%APPDATA%\AgentMochi\summary.json`，文件损坏时隐藏摘要，可运行 `agentmochi summary show` 恢复默认显示。
- 工具窗在主屏工作区内沿任务栏边缘放置。自动隐藏时仍为任务栏展开留出空间。全屏时隐藏，定位失败时保留托盘。从 v0.0.9 起，可以点击摘要和 `+N` 查看账号。
