# 本地配置、凭据与额度样本

[图形界面接入指南](getting-started.zh-CN.md#连接服务) · [连接与授权](settings.md) · [服务核验表](providers.md)

以下是命令行和数据格式参考。日常添加账号和测试连接可直接在设置中完成。

v0.0.20 起，[更新记录与下载目录](releases/distribution.md)独立于账号配置。自动检查默认关闭。卸载保留用户数据，回退程序不会还原旧配置。中转站的站点凭据、本地用量日报和订阅见[设置指南](settings.md)。

在 PowerShell 中运行 [构建步骤](build.md) 后可试用以下命令。此处的配置和凭据命令均不联网。自 0.0.3 起，[余额查询](balance.md)需要单独授权联网。命令行初次建档可显式执行 `init`。重复初始化不会覆盖已有文件。

```powershell
$mochi = ".\target\release\agentmochi.exe"
& $mochi config init
& $mochi config check
& $mochi config interval 60
& $mochi config restore
& $mochi config check
```

初始间隔 180 秒。interval 接受正整数秒数，v0.0.7 起作用于[已授权的托盘后台采集](monitor.md)。单独修改间隔不会授予后台访问权限。restore 以最后一次成功更新前的有效备份覆盖当前配置。手动编辑前请自行备份，手动修改不会产生备份。

| %APPDATA%\AgentMochi 下的文件 | 用途 |
|---|---|
| config.json | 版本、刷新间隔、账号 ID、服务、标签及启用状态。不得填入密钥 |
| config.json.bak | 上一次配置，恢复前校验结构、版本与字段值 |
| `updates.json` 和 `updates-error.json` | 更新偏好和已验证的发布清单。检查失败时单独保存时间和错误类别 |
| `updates-error-pending.json` | 诊断文件无法替换时暂存错误类别和时间。两份诊断同时存在时按写入序号显示较新的一份，正常写入或成功检查后尝试清理 |
| `updates-api-retry` | [备用检查](releases/distribution.md)只记录 GitHub API 可重试时间，单位为 Unix 秒。到期或异常时忽略 |
| monitor\authorizations.json | 持久后台授权，按服务、账号 ID 和授权代次区分 |
| monitor\schedules | 各账号调度、限流、失败计数和暂停状态 |
| coordination | 同一账号并发刷新时共享的本地结果，包含额度数据 |
| history.sqlite3 | 本地明文 SQLite 历史与诊断，读取范围见[监控说明](monitor.md) |
| config.lock | 通过文件锁串行化写入。进程退出时锁自动释放 |
| credentials\7.dpapi | 示例账号 7 的当前 Windows 用户 DPAPI 密文，与服务和账号 ID 绑定 |
| quota\claude\8.json | 示例账号 8 的最近一次有效状态栏额度样本，含账号 ID、采样时间与窗口数据 |
| quota\claude\8.lock | 并发写入同一账号样本时使用的锁文件 |
| snapshots\glm\9.json | v0.0.5 起，示例账号 9 最近的刷新状态、时间及上次成功指标 |
| snapshots\glm\9.lock | 同一服务和账号的刷新锁 |
| settings.json | v0.0.10 起保存语言、提醒阈值、皮肤选择、历史保留期等本地设置；不含凭据 |
| `sprite-packs\<角色>.pack` | v0.0.21 起，[精灵皮肤中心](skins.md)按需下载的独立成品，安装版和便携版共用 |
| `sprite-packs\<角色>-<修订>.prompt` | 单字节的已提示或已忽略标记，不含账号、凭据和用量 |
| `skins\<服务>.pack` | 从本地清单导入的自定义皮肤。移除下载包时保留 |
| settings.json.bak | 上一次有效设置，供回滚与故障恢复 |
| account_ids.json | 已分配的最大账号 ID，删除账号后也不复用旧 ID |
| summary.json | 任务栏可见性、置顶顺序、告急优先和活跃窗口。历史布局字段只用于兼容 |
| indicator-style.json | 选择过其他样式后保存任务栏外观。缺少文件或无法识别内容时使用用量环 |
| activity_sources.json | v0.0.13 起保存按服务明确授权的本地日志绝对路径（仅本地，禁止进入导出包或诊断日志） |
| activity_state.json | v0.0.13 起保存活跃检测基线、最后活跃时间及额度比较键；含服务/账号/指标键、最后一次有效额度值与时间，不含路径或正文 |
| activity.lock | 串行化活跃授权与状态文件写入的锁文件 |
| alerts.json | v0.0.12 起保存提醒基线、错误状态、通知冷却、忽略与静音截止时间；不含凭据 |

[统一命令](cli.md)中的 `refresh` 为 deepseek、kimi、openrouter 和 glm 各建独立子目录。快照是本地明文 JSON，包含额度信息，请勿公开。如需清理，先撤销授权并退出托盘，等手动命令结束后再操作。仅删除快照不会清除共享结果或数据库历史。原有 `balance` 命令不更新快照。为同一 ID 更换 Key 后请重新刷新，切换实际账号请用新 ID，避免沿用旧指标。

从 0.0.4 起，只有手动配置 [Claude Code 桥接](quota.md) 后才会产生该服务的样本。停用桥接并等命令退出后，可删除对应 ID 的 JSON 和锁文件。删除后下次查询显示等待数据。Codex 的单次查询不在此目录保存限额或客户端路径。

Codex 和 Copilot 启用监控后，`monitor/runtimes/<账号 ID>.bin` 由当前用户的 Windows DPAPI 保护。本机程序方式保存程序路径、程序摘要和登录指纹。[Codex OAuth](monitor.md#codex-oauth) 只保存登录目录指纹和用户、工作区的组合指纹，不保存令牌、原始登录文件或响应。停止监控会清理绑定及 Codex 自动快照。用量历史按本地账号保留。

同一台电脑的同一 Windows 用户下，Codex 各别名和连接方式共用服务端的限流等待时间。`monitor/codex-retry-until` 只记录可以重试的 Unix 秒数。`monitor/codex.lock` 用于协调同时发起的请求。关闭监控不会清除尚未到期的限流等待。

## 离线试用

当前通过编辑 config.json 添加账号。下面是一个完整的虚构示例。已有配置只需在 accounts 中追加账号。ID 必须是唯一正整数，不能将旧 ID 分配给新账号。省略 enabled 时默认禁用。

```json
{
  "schema_version": 1,
  "refresh_seconds": 180,
  "accounts": [
    {"id": 7, "provider": "kimi", "alias": "本地测试", "enabled": true}
  ]
}
```

```powershell
& $mochi config check
& $mochi credential set 7
& $mochi credential check 7
```

在交互终端输入 y 确认，其他输入取消。set 会覆盖该账号已有密文，请只用虚构测试值。输入内容隐藏，禁止通过命令行参数传入密钥。check 只验证本地解密。取消、非交互输入和禁用账号均不访问密钥文件。解密失败时保留原文件，确认 Windows 用户及账号后可重新录入。

当前没有图形化账号管理。测试结束如需清理，在退出程序后删除对应测试账号的 dpapi 文件，并从当前配置和备份中移除测试条目。恢复配置不会恢复已删除或被覆盖的密钥。

自 v0.0.10 起可从托盘或摘要打开设置窗口，或使用 `agentmochi settings`、`agentmochi account`、`agentmochi history clear <ID>` 管理本地偏好与账号，详见[设置与账号管理](settings.md)。删除账号会先要求交互确认并清理该账号的本地凭据、历史、授权与缓存。
