# 任务栏额度摘要

使用 `agentmochi tray` 启动托盘。主屏任务栏旁的原生工具窗显示本地读数，不需要打开终端查看每一次变化。摘要不授予后台查询权限。需要自动更新时，按[后台采集指南](monitor.md)单独授权。

## 六种显示模式（v0.0.13）

右键任务栏摘要或托盘图标，在「显示模式 / Display mode」子菜单切换；也可用 `agentmochi summary mode <smart|quiet|fixed|dots|carousel|active>`，或打开[设置窗口](settings.md)。切换模式不会清空置顶、固定选择或账号授权。告急优先开关跨模式沿用。

| 模式 | 显示与交互 | 脱敏示意图（文本） |
| --- | --- | --- |
| 智能 `smart` | 默认最多三格；开启告急优先后按告急、活跃、置顶、其余排序。最多置顶两家，可拖动置顶格调整顺序，告急解除后自动恢复原置顶顺序。 | `[!告急] [DS 80%] [KM 70%] +1`；无告急时 `[DS 80%] [KM 70%] +1` |
| 安静 `quiet` | 平时只显示一个可点击圆点；点击打开总览。开启告急优先且存在告急时临时显示告急格，恢复后回到圆点。 | `●`；告急时 `[CX !10%]` |
| 固定 `fixed` | 独立保存 2–4 家服务和顺序，不占用两家置顶上限，支持四家同屏；顺序可用 `summary fixed` 或设置窗口调整。未选择或可用服务不足两家时显示明确引导。 | `[OR 50%] [DS ¥80] [KM ¥70] [GL 未知]` |
| 点阵 `dot_matrix` | 每家启用服务一个约 16 DIP 的小环，悬停和点击定位到对应服务。多账号告急且开启告急优先时合并显示数量。未知值只画灰色轨道，纯余额以圆心颜色提示状态，耗尽为红心空环。 | `○ ◐ ● ◎`（每环对应一家服务） |
| 轮播 `carousel` | 每页轮换 1–2 格，仅选已启用且状态正常的服务；默认仅置顶，可切换为全部正常服务；间隔 3–60 秒，默认 10 秒。悬停暂停，移开重新计满间隔；切换时旧页淡出、新页淡入，命中区域与显示内容同步。无人置顶或置顶项均不正常时显示可点击引导。 | `[DS 80%] [KM 70%]` →（10 秒）→ `[GL 60%] [OR 50%]` |
| 活跃 `active` | 最近活动优先，最多两家；无有效活动时回落到智能排序（最多两家）。活跃信号与授权见下文。 | `[DS ¥80] [KM ¥70]` |

跨模式规则：开启告急优先后先预留告急格；多个告急按**账号**合并，折叠 `+N` 只统计未露出的**服务**。告急项不参与轮播、不重复展示；空间不足时临时替换最后一项，解除后自动恢复。关闭告急优先后不强插告急格，各模式按原顺序显示，面板仍能查看全部告急。无候选、仅一家、全部告急或候选动态增删时保持稳定，不崩溃、不空转。

### 活跃检测与授权（v0.0.13）

智能和活跃模式默认使用两类信号：

1. **已授权日志文件的修改时间**：只调用文件元数据接口，不读取正文、不扫描用户目录、不读取命令行或会话内容。每个服务需显式授权一个本地文件的绝对路径；首次发现只建立基线，同一时间戳不续期，时间回退、文件消失或无权限时安全降级。修改时间前进后在 1 秒轮询周期内（10 秒内）生效。
2. **已有有效额度读数的下降**：只比较同服务、账号、指标、单位和重置周期的相邻有效读数。首次基线、重复快照、过期/错误、充值回升、周期重置和跨账号差值均不判活；不为检测额外联网，也不改变刷新、计费或后台授权。

默认从最后一次有效活动起 180 秒过期，可用 `summary active-window` 或设置窗口配置。进程存在只作辅助，不单独判活或延长有效期。撤销授权或禁用账号后立即停止相应检测并清除该来源的活跃状态。活动变化只影响摘要顺序，不触发额外通知或角色动画。

```powershell
.\agentmochi.exe summary activity authorize deepseek "C:\fictional\deepseek.log"
.\agentmochi.exe summary activity status
.\agentmochi.exe summary activity revoke deepseek
```

Windows 仅接受本地盘普通文件，拒绝 UNC、映射网络盘、设备路径、符号链接及包含重解析点的路径。日志路径与授权只保存在本地 `activity_sources.json`，不进入导出包、设置 JSON 或诊断日志；活跃状态文件含服务/账号/指标键、最后一次有效额度值与时间，不含路径或正文。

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
| `agentmochi summary mode quiet` | 切换六种显示模式之一：`smart`、`quiet`、`fixed`、`dots`、`carousel`、`active` |
| `agentmochi summary fixed deepseek kimi glm openrouter` | 设置固定模式的 2–4 家服务及顺序；不带服务名清空 |
| `agentmochi summary carousel pinned` | 轮播仅选置顶（默认）；`all` 包含全部正常服务 |
| `agentmochi summary carousel interval 10` | 设置轮播间隔（3–60 秒，默认 10 秒） |
| `agentmochi summary active-window 180` | 设置活跃过期窗口（1–86400 秒，默认 180 秒） |
| `agentmochi summary activity authorize <服务> <绝对路径>` | 授权一个服务的日志元数据检测（不读取正文） |
| `agentmochi summary activity revoke <服务>` | 撤销授权并清除该日志来源活跃状态 |
| `agentmochi summary activity status [--json]` | 查看授权服务与当前活跃服务，不显示路径 |
| `agentmochi summary hide` | 隐藏读数，保留托盘和已授权的后台采集 |
| `agentmochi summary show` | 再次显示 |

共享屏幕前建议隐藏摘要。要核对各账号的本地数据，可运行 `agentmochi status --json`。输出可能包含账号别名。悬停、左键明细和右键快捷操作见[账号明细](panel.md)。

## 读数与位置

- 摘要只列已启用账号。没有这类账号时只显示托盘。标记 KM、DS、CL、OR、GL、CX 分别对应 Kimi、DeepSeek、Claude Code、OpenRouter、GLM 和 Codex。摘要不显示别名。
- Claude Code 在未重置的窗口中选剩余最低的一项。OpenRouter 有明确正上限时显示 Key 剩余百分比。DeepSeek 和 Kimi 显示带币种的金额，保留两位有效数字。GLM 的百分比含义尚待实测，Codex 的手动结果未持久化，两者当前显示「未知」。
- 剩余不超过 20% 时警告，不超过 5% 时紧急，零或负值表示耗尽。按原值判断后再取整。大于 50% 的进度条为绿，20% 到 50% 为黄，低于 20% 为红。无分母的金额只在非正时告急。
- v0.0.12 起摘要与明细、Toast、AI 娘共用同一风险判定：阈值可在设置中配置，金额按币种处理；订阅达到三个连续样本后若预计严格早于重置耗尽会提示紧急（预测慌张），七日余额预计不足三天提示警告。估算依据、原始值、重置时间和无法估算原因在明细中展示，见[风险与提醒](alerts.md)。
- `!` 表示告急，`?` 表示旧读数。授权曾有效又失效时显示「!授权失效」。没有有效数据时不推算余额。默认显示偏好保存在 `%APPDATA%\AgentMochi\summary.json`（含模式、固定服务、轮播范围/间隔、活跃窗口）；旧配置缺少新字段时保留原可见性、格数、置顶和告急开关，并使用智能模式。文件损坏或新字段越界时隐藏摘要，可运行 `agentmochi summary show` 恢复默认显示。
- 工具窗在主屏工作区内沿任务栏边缘放置。自动隐藏时仍为任务栏展开留出空间。全屏时隐藏，定位失败时保留托盘。从 v0.0.9 起，可以点击摘要和 `+N` 查看账号。
