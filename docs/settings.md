# 设置、导入导出与多账号管理

[文档目录](README.md) · [本地数据](local-data.md) · [后台采集](monitor.md) · [账号明细](panel.md)

第一次设置请看[图文指南](getting-started.zh-CN.md)。在「通用」选择「登录 Windows 时启动」并保存即可开启自启。服务查询权限在「连接与授权」按账号管理。

## 按页面查找

在 [v0.0.28](releases/v0.0.28.md) 中按 **Ctrl+F**，输入“开机自启”“免打扰时段”或“Privacy mode”等中文或英文字词。侧栏只筛选设置入口，账号名称、凭据和输入值不参与搜索。单击结果，或在只有一个结果时按回车打开。按 Esc 或点搜索框的清除按钮恢复全部入口。

修改数值或时间后点击「保存」。校验失败时，窗口会跳到对应页面，展开并聚焦待修正的输入框。例如免打扰的开始和结束不能相同。修正后需要再次保存。

在「连接与授权」管理已有账号。打开此页或点击「重新检测」时会检查本机搜索路径中的程序，检测不会执行程序或读取登录信息。手动查询与后台监控分别确认。查询一次不会开启监控或改变其他账号的授权。

Codex 默认使用本机程序。和 GitHub Copilot 一样，使用程序时请核对当前登录和可执行文件。若 Codex 已用 ChatGPT 登录并将登录信息保存在文件中，也可以选择 [OAuth](monitor.md#codex-oauth)，核对登录归属后直接查询，无需填写程序路径。已有监控要先关闭，才能改用其他来源。四家密钥服务和 Claude 状态栏样本也可单独授权[自动刷新](monitor.md)。

[v0.0.17](releases/v0.0.17.md) · 「中转站」支持独立站点凭据与手动刷新。站点记录单独保存在 relays.json，删除时移除对应密文。自动识别只向指定域名发送请求，手动回退支持自定义 HTTPS 地址、密钥头和数字路径。

[v0.0.18](releases/v0.0.18.md) · 「通用」可以打开隐私模式。订阅页记录本机费用和日期，每个账号一份，按币种折算月均。

[v0.0.30](releases/v0.0.30.md) · 隐私模式生效时收起旧提示与仪表盘，清空未提交的密钥。重新打开仪表盘后，账号名、金额与订阅信息隐藏，额度百分比仍可见。设置窗口也会同步开关，保存其他选项会保留当前隐私状态。共享屏幕前请确认切换已生效。隐私模式不撤回已经送达的系统通知，命令行和本地文件也不受界面遮挡保护。导出的设置包含账号别名，请妥善保管。

[v0.0.19](releases/v0.0.19.md) · 在「用量统计」导入日报、查询 Sub2API，或打开官方服务状态页。隐私模式会遮挡统计页。

[v0.1.5](releases/v0.1.5.md) · 在「更新」控制自动下载或手动检查。已安装的应用在后台校验新版，设置侧栏出现红点后点「重启并更新」。[更新与回退](releases/distribution.md)

[v0.0.21](releases/v0.0.21.md) · 「精灵」提供八套[按需安装的动画](skins.md)，支持自选组合、预览、修复和移除。推荐只使用已启用账号的有效读数。「本地皮肤…」保留自定义导入。

## 设置入口

设置和账号详情的页头右侧有最小化与关闭按钮。拖动左上标志、页标题或顶部空白可移动窗口。Alt+Tab 切换窗口，Alt+Space 打开系统菜单，Alt+F4 关闭。切换应用、移动到另一显示器或最小化时保留草稿。提醒设置需保存，皮肤安装和移除单独生效。

开启系统高对比后，使用系统文字和背景色，当前语言以反色显示。切换界面语言并保存后，账号详情和悬停提示中的读数标签随之更新。自定义账号名称保持原文。

「任务栏」页可选择自动、10 秒轮换或并排。打开「显示账号」下拉框，勾选具体账号，或选择「全部账号（含新增）」。勾选只影响任务栏。告急优先开关仅在自动模式生效。详见[展示方式与账号](summary.md#选择展示方式和账号)。

设置和账号详情使用 egui 双栏布局。按 [DESIGN.md](../DESIGN.md) 使用固定灰白底和紧凑列表，左侧蓝线标识当前页。鼠标需在开关轨道上按下并松开，点击说明或留白不生效。用 Tab 与 Shift+Tab 移动焦点，空格切换开关，保存提交修改，关闭放弃未保存的表单输入。皮肤导入和重置通过独立确认生效。

选择左侧「添加账号」，展开「服务」即可按标志和全名选择九家服务。缩写版保留服务全名。切换服务会清空上一个服务的密钥草稿。不同服务所需字段和可用查询方式会随选择更新。

打开设置或添加账号时，主程序会启动一个临时设置进程。再次打开会唤回现有窗口并保留正在输入的内容。下载中关闭设置时可以选择继续下载或取消后关闭。退出时会先完成正在进行的本地写入。保存偏好、预览和打开详情由托盘接收请求，添加账号的密钥由设置进程就地处理，不经窗口间消息传递。

单击仪表盘顶部的「设置」可打开设置窗口。也可以右键单击用量环或通知区图标，选择「设置…」（英文界面为 Settings…）。窗口只编辑本地偏好，保存请求在后台线程写盘，不阻塞托盘消息循环和正在进行的刷新。

左侧可切换通用、任务栏、提醒、精灵和添加账号。前四页共用偏好草稿，添加账号单独保存。离开添加页会清空密钥，重复点击当前页仍保留输入。[精灵皮肤](skins.md)单独生效。

- 界面语言：简体中文 / English。菜单、设置窗口、明细标签和明细文本使用所选语言；设置内即时预览。切页、重复打开已显示的窗口和后台刷新都会保留草稿。保存后其他窗口跟随新语言。
- 登录自启：设置窗口与托盘菜单都读写当前用户 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `AgentMochi` 值；同名外来值不覆盖、不删除。导出/导入不会修改系统登录自启。
- 在「任务栏」点选[用量环、单行或进度条](summary.md)，下方示例会随选择变化。保存后生效。隐藏后，通知区仍可打开仪表盘和设置，已授权的采集继续运行。
- 刷新：`refresh_seconds` 写入 `config.json`，作用于已授权的后台采集与过期判断；不会授予后台监控权限。
- 在「提醒」中设置警告与紧急百分比阈值（默认 20% 和 5%，紧急不得高于警告）、同级提醒间隔（默认 30 分钟）、免打扰时段及文字提醒开关。金额阈值按币种另存。
- 同级提醒间隔留空时，同一账号、指标和周期内每个级别只提醒一次。填数字时，恢复正常后再次达到同一级别需满足设定的间隔，填 0 表示无需等待。连续的同级读数不会定时重发。悬停问号可查看说明。
- 在「提醒」中调整位置。选显示器后，在缩略图中单击、拖动或按方向键微调。点「预览文字」可先看效果，保存后应用。默认跟随主屏右下角，拔掉所选屏幕后临时使用主屏。重新连接时按系统显示器编号恢复，接线变化后请核对编号。
- 文字提醒由 AgentMochi 显示。启用「未显示精灵时用文字提醒」后，没有匹配皮肤或动画启动失败时显示文字。同一事件只展示一次。v0.1.2 的同一开关控制 Windows 横幅。
- [精灵形象](ai-characters.md)按服务分别绑定，账号标签随事件显示；聚合平台不冒充具体模型。只有额度首次进入预警或风险升级（含预测慌张）时才在所选工作区短暂显示对应精灵；临时查询失败和重新连接只更新状态，不弹窗。明确的授权失效和新读数确认的额度恢复仍可显示文字提醒。首次采样只建基线，连续同级读数不重复；同级默认冷却 30 分钟、升级立即提示，全屏/勿扰/静音/自定义时段禁止弹出且不补发，网络恢复不代表额度恢复。角色播放 5 秒后完全隐藏并释放资源、不抢焦点、不保留静帧或待机循环；旧 `character_resident` 配置仅兼容读取并规范为 `false`，设置窗口与 CLI 不提供常驻入口。可在设置窗口[安装动画或导入本地皮肤](skins.md)，缺少对应素材时只保留文字提醒。
- 历史保留期：1–3650 天，默认 30 天；保存后和托盘重启时按当前保留期清理超期历史。

命令行也可查看或修改设置（不含系统登录自启，以避免误改真实注册表）：

```powershell
agentmochi settings show
agentmochi settings show --json
agentmochi settings set language en-US
agentmochi settings set language zh-CN
agentmochi settings set refresh 180
agentmochi settings set warning 20
agentmochi settings set emergency 5
agentmochi settings set toast on
agentmochi settings set character on
agentmochi settings set cooldown 30
agentmochi skin apply deepseek "D:\Art\DeepSeek\skin.json"
agentmochi skin reset deepseek
agentmochi settings set history-retention 30
agentmochi settings set quiet-hours 22:00-07:00
agentmochi settings set quiet-hours off
agentmochi settings set currency-threshold CNY 5 1
agentmochi settings set summary-mode carousel
agentmochi settings set fixed deepseek kimi glm
agentmochi settings set carousel-scope all
agentmochi settings set carousel-interval 10
agentmochi settings set active-window 180
agentmochi settings cleanup
```

阈值倒置、超出范围、未知皮肤或坏输入会返回错误并保留上次设置。

## 导入导出

```powershell
agentmochi settings export D:\backup\agentmochi-export.json
agentmochi settings import D:\backup\agentmochi-export.json
```

导出使用版本号 `schema_version: 1` 与固定字段白名单，包含语言、提醒设置、内置皮肤选择、历史保留期、刷新间隔、任务栏偏好（保留历史格式兼容字段），以及账号的服务和别名。明确排除密钥、DPAPI 密文、本地路径、请求头、授权信息（包括活跃检测日志路径与授权）、账号 ID、默认账号绑定、启用状态与后台监控授权。导入前完整校验版本、格式、字段与数值。坏文件、版本不兼容或校验失败时不修改任何本地数据。旧版导出没有样式字段时按用量环导入，保留可见性、置顶顺序和告急开关。如需在 v0.1.0 中导入，请先在任务栏设置中选择「自动」「全部账号（含新增）」和「用量环」并保存，再导出。导出时用服务和别名记录所选账号，导入时重新匹配本机账号。名称有歧义时不自动绑定。旧版无法识别新账号范围和留空的间隔，如需回到旧版，请先改为全部账号并填写数字间隔。

导入只新增当前不存在的「服务 + 别名」账号，这些账号固定为禁用状态、分配新的本地 ID，不会复制凭据、后台授权、调度、历史或缓存，也不会修改已有账号、默认账号绑定或系统登录自启。导入后的设置与摘要偏好写入失败时会回滚原配置、设置和摘要文件。

活跃检测的日志授权入口在命令行：`agentmochi summary activity authorize <服务> <绝对路径>`、`revoke <服务>`、`status [--json]`。授权只检查文件修改时间，不读取正文、不扫描目录；路径与授权不进入导出包或诊断日志，撤销授权或禁用账号会立即清除相应活跃状态。详见[任务栏摘要](summary.md)。

## 多账号管理

```powershell
agentmochi account add deepseek "个人"               # 新 ID，默认禁用
agentmochi account add kimi "工作" --enabled         # 显式启用
agentmochi account list
agentmochi account rename 7 "新标签"
agentmochi account disable 7
agentmochi account enable 7
agentmochi account default kimi 7
agentmochi account delete 7
agentmochi history clear 7
```

- 添加账号分配单调递增的新 ID；删除后添加不会复用旧 ID，避免把旧凭据、历史或缓存绑定到新账号。
- 禁用账号会撤销该账号的后台监控授权；在途请求在提交前发现配置变化即丢弃迟到结果，不再写快照、历史或产生提醒。重新启用不会自动恢复后台授权，仍需 `monitor enable`。
- 每家服务可指定一个默认摘要账号。`account default` 或在明细窗口点击「切换查看账号」只改变 AgentMochi 的摘要与默认查看对象，**不改变第三方工具的登录、配置或计费账号**。其他已启用账号继续独立监控；非默认账号告急时，摘要告急格与明细会带出账号标签。
- `history clear <id>` 经交互确认后只清空该账号的历史样本与诊断，不删除账号、凭据、授权或缓存。
- `account delete <id>` 经交互确认后清理该账号的本地配置、DPAPI 凭据、历史与诊断、后台授权、调度、协调标记、额度缓存、Claude 样本和默认摘要绑定。其他账号及第三方配置不受影响；缺少交互确认时取消且不修改数据。

## 本地文件变化

新增 `settings.json`（及 `settings.json.bak`、`settings.lock`）与 `account_ids.json`（及 `account_ids.lock`）。任务栏样式单独存放在 `indicator-style.json`，原有的可见性、置顶和告急偏好仍在 `summary.json`。活跃检测使用 `activity_sources.json`（本地日志授权路径，禁止导出/诊断）、`activity_state.json`（仅服务/账号/指标键与时间，不含路径）与 `activity.lock`。`config.json` 仍为 v1。设置、账号与活跃文件均使用同目录临时文件原子替换，不保存密钥或凭据。

## 未验证与限制

- 真实账户对账仍见[核验表](providers.md)；本版离线测试使用临时目录与虚构数据。
- 登录自启仅通过假注册表单元测试和托盘菜单既有路径验证；人工验证应在一次性测试账户进行，不修改真实自启项。
- 旧版显示模式与轮播命令已移除。更早的交互记录见 [v0.0.13 交接文档](agent/handoff-v0.0.13.md)。
