# AgentMochi 需求分析简报

> **原始简报存档。** 下文保留立项时的名称、交互设想与排期。请从[文档目录](README.md)查看当前版本，发布条件见[验收表](acceptance.md)。

> 用途：交给另一个 AI 做需求分析、方案评审、任务拆解。
> 产品形态：Windows 桌面开源工具（Rust），把各家 AI 编程 Agent 的订阅额度与 API 余额聚合起来，常驻任务栏/托盘显示。
> 状态：想法已讨论、方向已定，尚未开始编码。
> 名称：**AgentMochi**（中文昵称：麻薯）。命名查重：GitHub 无同名项目，crates.io 未被占用；备选：MochiGauge、QuotaTama、TokenTama。

---

## 1. 一句话定位

**Windows 上最全、最轻、可执行的 AI 额度中心**——像 BatteryHub 显示无线设备电量那样，在任务栏常驻显示 Claude Code、Codex、Cursor、DeepSeek、Kimi、GLM、OpenRouter 等各家 AI 的剩余额度/余额，并在额度告急时按需启用对应模型的 AI 娘提醒。

对标并超越：macOS 的 CodexBar（23.8k★）、Windows 的 Claude-Code-Usage-Monitor（756★）、TokenMonitor（357★）、WhereMyTokens（91★）。

---

## 2. 背景与目标

### 2.1 用户想法演进

1. 最初想找一个开源软件做 Rust 重构；看过 BatteryHub（无线外设电量 Rust 重写）、TranslucentTB 等 Windows 小工具。
2. 后来转向"不一定重构，做有痛点、有创新的小工具"。
3. 最终聚焦：**把各家 Agent 的额度/余额聚合起来，像 BatteryHub 那样在任务栏或其他地方显示**。
4. 安卓端讨论过，结论是**先做 Windows 端**（安卓端小组件方案暂缓）。
5. 新增创新点：**可选的社区 AI 娘形象**——当额度降到用户设定的阈值时，弹出对应形象的"萎靡/没电"状态。

### 2.2 产品目标

- 覆盖最全：订阅套餐额度 + API 余额 + 中转站 + 自定义适配器。
- 体积最小、资源占用最低：纯 Rust 原生，不依赖 WebView2/Electron。
- 不只是"看"，还能"管"：多账号、告警、自动切换/故障转移。
- 情感化表达：任务栏数字 + AI 娘状态提醒，形成传播点。
- 本地优先、开源、零遥测、凭据不上传。

---

## 3. 竞品现状与突破口

| 竞品 | 平台/技术 | 规模 | 优点 | 短板 |
|---|---|---|---|---|
| CodexBar | macOS / Swift | 23.8k★ | 119 家 provider、菜单栏极简、会话/周窗口、积分、合并图标 | 仅 macOS |
| Claude-Code-Usage-Monitor（CodeZeno） | Windows 任务栏+托盘 / Rust | 756★ | 原生单 exe、9 家订阅额度、多账号、主题、winget | 占任务栏空间多；API 余额/中转站弱；无自动切换；无萌化 |
| TokenMonitor | 跨平台托盘 / Tauri+Svelte | 357★ | 用量/成本/模型占比/历史/预测/悬浮球/6 家 | WebView2 较重；Windows 托盘仅 tooltip，任务栏不常显 |
| usage | Python | 403★ | 多 Agent 额度常显 | Python、非原生 |
| WhereMyTokens | Windows / TypeScript | 91★ | 任务栏 mini（5h/7d 两行）、中文、本地优先 | 仅 3 家；偏重 |
| CodexBar-Win | Windows 托盘 / Python | 109★ | Claude Code 额度 | 仅一家、Python |
| ai-usagebar | Linux Waybar / Rust | 834★ | 多 provider（含 GLM/DeepSeek/Kimi/OpenRouter） | 仅 Linux |
| all-api-hub | 浏览器扩展 / TS | 5.1k★ | New-API/Sub2API 余额、签到 | 偏中转站账号管理，不是编程 Agent 监控 |
| Android 生态（usAge、APIBalance、balance-widget、quota-widget、CodexBar-android、AIUsage、AI Limits、PhoneBox 17k★） | 安卓 | — | 余额/额度小组件已很卷 | 手机拿不到桌面 CLI 登录态；先不做安卓 |

**我们的差异化**：

1. 订阅额度 + API 余额 + 中转站，一个工具全包。
2. 原生 Rust、任务栏组件不占空间、极低内存。
3. 任务栏"智能优先级 + 轮播 + 活跃优先"显示策略（见第 4.2 节）。
4. 可执行：多账号自动切换/故障转移。
5. AI 娘提醒：额度阈值触发萎靡状态，可换皮肤包。
6. 开放适配器生态 + 零遥测 + 凭据只读/加密。

---

## 4. 功能需求

### 4.1 数据接入（Providers）

**v0.1 首发 9 家**（用户已确认：国际 Agent + 国内余额全覆盖）：

| Provider | 类型 | 数据来源（待实现时验证） |
|---|---|---|
| Claude Code | 订阅额度（5h / 每周） | 读 `~/.claude/.credentials.json` 的 OAuth access token（只读）→ `GET https://api.anthropic.com/api/oauth/usage`，解析 `five_hour`、`seven_day` 的 `utilization` 与 `resets_at`；可选接入 Claude Code statusline 桥接 |
| Codex（ChatGPT） | 订阅额度（5h / 每周）+ credits | 读 `~/.codex/auth.json` → `GET https://chatgpt.com/backend-api/wham/usage`（带 `ChatGPT-Account-Id`），解析 `rate_limit.primary_window` / `secondary_window` 的 `used_percent`、`limit_window_seconds`、`reset_at`；回退读取最新会话 JSONL 中的 `rate_limits` |
| Cursor | 订阅额度 / 按需消费 | 读 `%APPDATA%/Cursor/User/globalStorage/state.vscdb` 的 `cursorAuth/accessToken`；用 JWT `sub` 拼 cookie `WorkosCursorSessionToken={userId}::{token}` → `GET https://cursor.com/api/usage-summary` |
| GitHub Copilot | 订阅额度（premium requests 等） | token 来源：环境变量 `COPILOT_GITHUB_TOKEN`/`GH_TOKEN`/`GITHUB_TOKEN`、Copilot CLI / gh CLI 登录（Windows Credential Manager）→ `GET https://api.github.com/copilot_internal/user`，解析 `quota_snapshots.premium_interactions` 等 |
| DeepSeek | API 余额 | `GET https://api.deepseek.com/user/balance`（Bearer），解析 `balance_infos[].total_balance/currency/granted_balance/topped_up_balance` |
| Kimi（Moonshot） | API 余额 | `GET https://api.moonshot.cn/v1/users/me/balance`（Bearer），解析 `available_balance/voucher_balance/cash_balance` |
| 智谱 GLM | Coding Plan 额度（5h/周）或余额 | 需进一步确认官方接口（Coding Plan 有 5 小时与每周积分额度）；实现为可配置 endpoint + 灵活解析 |
| SiliconFlow | API 余额 | `GET https://api.siliconflow.cn/v1/user/info`（Bearer），解析 `data.totalBalance/balance/chargeBalance` |
| OpenRouter | API 余额 / key 限额 | `GET https://openrouter.ai/api/v1/key` 与/或 `/api/v1/credits`（Bearer），解析 `usage/limit/limit_remaining/total_credits/total_usage` |

**后续扩展**：

- 订阅/套餐：Gemini CLI、Antigravity、OpenCode Go、Grok、Mistral Vibe、Kimi Code、MiniMax、Qwen/百炼、火山方舟 Coding Plan、小米 MiMo、Qoder 等。
- 中转站：New API、Sub2API、One API（地址 + Key，自动识别站点和余额）。
- 自定义适配器：用户填写 HTTP GET + Headers + JSON 路径映射，即可接入任意返回余额/配额的接口。
- 声明式 adapter manifest + 社区贡献机制（长期）。

**适配器通用要求**：

- 每个 provider 独立状态：`ok / needs_auth / error / unsupported`，错误原因可读（凭据缺失、过期、网络、HTTP 错误、解析失败）。
- 灵活 JSON 解析，字段缺失不崩溃；原始响应可诊断查看（脱敏）。
- 轮询间隔可配（默认 1–5 分钟），失败退避（429 等）。
- 凭据只读、不写回、不上传；不擅自刷新第三方 CLI 的 token（除非调用官方 CLI 自身刷新）。

### 4.2 任务栏 / 状态栏显示

**设计原则**：任务栏是"注意力路由"，不是仪表盘。只回答"现在有没有哪家需要我管？"。完整数据放悬停/点击弹出面板。

#### 4.2.1 单个 chip 的信息设计

- 每个 provider 一个 chip：`[图标/字母标记] + 一个数字 + 2px 细进度条`。
- 订阅额度只显示该 provider 最紧张的窗口（如 Claude 取 5h 与每周中更低者），百分比取整。
- API 余额显示金额（两位有效数字，如 `¥23`、`$4.2`）。
- 颜色代表状态：绿（>50%）、黄（20–50%）、红（<20%）、灰（未知/错误）。
- 重置倒计时、窗口明细、消耗速度等只放在悬停提示和弹出面板，不占任务栏。
- 不使用厂商全名/logo，使用原创字形/字母标记，省宽度并规避商标问题。

#### 4.2.2 显示模式（用户可选，默认"智能模式"）

| 模式 | 占位 | 行为 |
|---|---|---|
| 安静 quiet | ~20px | 平时只显示一个小圆点/圆环；有告急才展开 |
| **智能 smart（默认）** | 最多 3 个 chip | 置顶 provider + 自动插入最紧急的；其余折叠为 `+N` |
| 固定 pinned | 用户定 2–4 个 | 只显示选中的，可拖拽排序 |
| 点阵 dots | 每家 16px 圆环 | 所有 provider 缩成迷你电量环，悬停看详情 |
| 轮播 carousel | 1–2 个 chip 位 | 定时轮换显示不同 provider |
| 活跃 active | 1–2 个 chip 位 | 谁正在消耗就显示谁；空闲时回落 |

#### 4.2.3 紧急度排序算法

第一层：严重程度

- **紧急**：按当前消耗速度预计会在重置前用完；或剩余 <5%；或余额为 0；或登录失效。
- **警告**：剩余 <20%；或余额按近 7 天日均消耗撑不过 3 天；或预计重置前会用完。
- **正常**：其他。
- **未知**：请求失败/未登录，默认不抢位，只在固定列表中出现。

第二层：同级比较

- 订阅额度：比较"预计还能撑多久"与"距重置还有多久"，撑不到重置的排前，比值越小越靠前。
- API 余额：按预计还能用几天排序。
- 再按用户置顶顺序、最近更新时间。

展示规则：

1. 用户置顶最多 2 个，永远显示。
2. 未置顶的进入"紧急"时自动插入，替换最不紧急的置顶项；解除后自动恢复。
3. 多个紧急项合并为"**N 个告急**"chip，点击展开。
4. 其余折叠为 `+N`。

#### 4.2.4 轮播（Carousel）规则

- 间隔可配，默认 10 秒（范围 3–60 秒）。
- 只轮播"已启用且状态正常"的 provider；范围可选"仅置顶"或"全部"，默认仅置顶。
- 告急项不参与轮播，固定占第一格。
- 悬停时暂停轮播，移开恢复。
- 每个 chip 必须带固定颜色 + 图标/字母标记（必要时短名），避免把不同 provider 的数字看混。
- 切换用短淡入淡出，不做位移滑动，避免任务栏布局抖动；可选页码小点。
- 用户可完全关闭轮播。

#### 4.2.5 活跃优先（"哪个正在消耗就展示哪个"）

检测"正在消耗"分三层，可靠度从高到低：

1. **本地会话日志活跃度（主）**：Claude Code、Codex、Cursor、Kimi Code、Gemini CLI、Antigravity 等会写本地会话日志；文件 mtime 或最后事件时间在 60–90 秒内视为活跃。只读时间戳，不读内容。
2. **额度数值变化（通用兜底）**：对比前后两次轮询，剩余百分比下降或余额减少 → 该 provider 正在消耗；适用于无本地日志的 API 余额类，延迟受轮询间隔影响。
3. **进程/前台窗口启发式（加分项）**：检测 `claude.exe`、`codex.exe`、`Cursor.exe` 等进程或前台窗口，只作辅助，不作为唯一依据。

展示规则：

- 活跃窗口默认 3 分钟（可配）。
- 同时活跃最多显示 2 个，按消耗量或最近活跃时间排序。
- 活跃 provider 自动顶到第一格，可带小脉冲点。
- 都不活跃时回落到智能模式或轮播。
- 可加"活跃时自动展开详情"选项，默认关闭。

#### 4.2.6 冲突优先级与配置

优先级：**告急（紧急/警告） > 正在活跃 > 用户置顶 > 轮播/其余**。

- `urgent_always_wins = true`（默认开）：即使 Claude 正在活跃，DeepSeek 余额告急仍占一格（如第一格 Claude 活跃、第二格红色 `DS ¥2`）。
- 关闭后完全按当前模式顺序，告急只在展开面板显示。

配置草案：

```toml
[taskbar]
mode = "smart"                 # quiet | smart | pinned | dots | carousel | active
max_chips = 3

# 轮播
carousel_interval_secs = 10
carousel_scope = "pinned"      # pinned | all
pause_on_hover = true

# 活跃优先
prefer_active = true           # smart/active 模式下生效
active_window_secs = 180
active_sources = ["logs", "delta", "process"]

# 冲突规则
urgent_always_wins = true
```

推荐默认组合：`smart` + `prefer_active = true` + `max_chips = 3`。

#### 4.2.7 交互与边界

- 左键点击 chip：弹出该 provider 详情（各窗口进度条、重置倒计时、余额明细、消耗速度、刷新、切换账号、打开仪表盘）。
- 右键：刷新、置顶、切换显示模式、设置、退出。
- 拖动排序置顶顺序；悬停只显示 tooltip，不改变任务栏布局。
- 支持多显示器、高 DPI；默认只放主屏或用户指定屏幕；记住位置。
- 全屏应用/游戏/演示时自动隐藏；支持勿扰。
- 仅数据变化时重绘，无持续动画，空闲 CPU≈0。

### 4.3 托盘、弹出面板、仪表盘

- 系统托盘图标 + 右键菜单（打开仪表盘、立即刷新、设置、退出）。
- 任务栏 widget 的弹出面板：全部 provider 列表、进度条、重置倒计时、余额、状态、操作。
- 完整仪表盘（egui，按需打开）：历史趋势、花费统计、模型占比、每账号详情、适配器管理、设置。
- 可选桌面悬浮球（always-on-top 小窗，显示最紧急/活跃项）。

### 4.4 预测与提醒

- 按当前消耗速度预测"还有多久用完"，并对比重置时间："按当前速度 23 分钟后用完，早于重置"。
- 重置时间线：未来 24 小时内各家的重置时间。
- 阈值提醒：90% / 75% / 50% 或用户自定义；Windows Toast 通知。
- 提醒带冷却/去重，只在状态转换时触发。

### 4.5 多账号与可执行操作（差异化）

- 每个 provider 支持多账号（工作/个人）。
- 账号管理：添加、启用、标签、凭据状态检测。
- 额度快用完时一键/自动切换到备用账号或备用 provider（Claude Code、Codex 等配置切换）。
- 后续可做：Codex 重置卡（reset credits）、自动排队、额度恢复时提醒。

### 4.6 AI 娘形象（阈值触发萎靡状态）——核心创新点

**用户原话**：各家都有萌化形象；当额度到达用户设定的界限，就弹出对应形象的萎靡状态。

**需求描述**：

- **人设说明**　“麻薯”是产品昵称。角色按需绑定。优先采用项目负责人认可、有社区二创参考的模型形象。缺少对应参考时保留服务标识和文字提醒，不为凑齐服务数量自创角色。单一团子换色不符合要求。
- 每个 provider 可独立绑定角色，支持皮肤包替换。角色表示服务身份，账号标签标明具体的监控对象。参考图中的其他模型和不同年龄版本均不增加接入或交付范围。
- 用户为每个 provider 设置阈值（如 20% 警告、5% 萎靡、0 耗尽）。
- 只有额度首次进入预警或风险升级时，才在屏幕右下角的可用工作区显示对应 AI 娘，避开任务栏。播放一次，5 秒内淡出并完全隐藏，不抢焦点，不保留静帧或待机循环。首次采样仅建立基线，连续同级读数、恢复和普通查询异常均不弹角色。
- 重置或充值后由新读数确认恢复，只更新额度显示。
- 扩展状态：预测即将耗尽时"慌张"；登录失效或 API 报错在摘要与明细中提示。

**状态机**：

| 状态 | 触发条件 | 表现 |
|---|---|---|
| normal | 额度正常 | 不显示角色 |
| warning | 剩余 ≤ 用户阈值（如 20%） | 冒出来提醒，流汗/困倦 |
| depleted | 剩余 ≤ 5% / 余额 0 / 预测马上用完 | 萎靡、躺平、没电 |
| recovered | 新读数确认恢复 | 更新摘要，不弹角色 |
| error | 登录失效/请求失败 | 在明细显示原因，不弹角色 |

**性能要求（用户明确关心）**：

- Rust 实现；不拖慢监控本身。
- 事件驱动：只有状态转换才创建/显示窗口；动画播放期间用定时器（30fps），播完停止定时器并隐藏；空闲 CPU 0%。
- 渲染方案：Win32 分层窗口（`WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST` + `UpdateLayeredWindow` 逐像素透明）或 Direct2D；不使用 WebView/Electron；不用 egui 持续重绘。
- 内存：按状态懒加载帧图（512×512 RGBA 约 1MB/帧），常驻目标 <20MB。
- AI 娘提醒模块与监控核心解耦，动画异常不影响数据采集。
- 同一 provider 冷却时间（如 30 分钟内不重复弹）；可"忽略本次/静音 1 小时"。

**皮肤包（开放格式，用户/画师可做）**

v0.0.15 已实现的格式见[皮肤包指南](skins.md)。下方是初期构想。当前包每个状态固定 30 帧、5 秒，在工作区右下角播放一次。

```
skins/<id>/
  skin.json        # 名称、作者、尺寸、锚点、各状态帧序列/fps/loop
  # 可选用 PNG 序列帧或精灵图
  warning.webp
  depleted.webp
  predicted.webp
```

- 第一阶段支持 PNG 序列帧、WebP/APNG、精灵图；后续可考虑 Lottie（velato/rlottle 绑定）。
- **版权**：不得内置各家官方/同人萌化形象、logo 或名称暗示官方关联；仅启用来源与分发许可已确认的默认素材，缺图时保留文字提醒；皮肤由用户自行提供，README 声明无关联。字体/图标同理。

**交互与礼貌性**：

- 点击角色 → 打开仪表盘；右键 → 忽略本次 / 静音 1 小时 / 换皮肤 / 设置。
- 适配多显示器和高 DPI，按可用工作区定位。
- 前台为全屏应用（游戏/演示）或系统勿扰/专注时自动不弹；支持免打扰时段。
- 动画结束立即隐藏并释放绘制资源。

### 4.7 CLI 与自动化

- `agentmochi status --json`：输出所有 provider 快照，供脚本/状态栏工具使用。
- `agentmochi providers` / `agentmochi add-key` / `agentmochi refresh` 等。
- 后续可提供本地 HTTP API 或 MCP 供其他工具查询。

### 4.8 设置项汇总

- Provider 启用/禁用、账号管理、API Key 输入（DPAPI 加密存储）、凭据路径覆盖。
- 刷新间隔、代理设置（可选）。
- 任务栏：显示模式、置顶列表、最大 chip 数、轮播间隔/范围/悬停暂停、活跃窗口时长/检测来源、urgent_always_wins。
- 提醒阈值、Toast 开关、勿扰时段。
- AI 娘：每个 provider 的皮肤、阈值、冷却、预警开关、音效（可选）。
- 外观：主题、语言（中/英，后续日/韩）、开机自启、多显示器选择。
- 数据：历史保存时长、导出/导入、清空历史。

---

## 5. 非功能需求

### 5.1 性能指标（目标）

- 安装包 < 5MB；便携单 exe 可运行。
- 常驻内存 < 10–20MB（含AI 娘提醒模块）。
- 冷启动 < 100ms（不含网络请求）。
- 空闲 CPU ≈ 0%；只有数据变化或动画播放时才有重绘。
- 轮询默认 1–5 分钟一次；失败退避。
- 支持 Windows 10/11 x64（后续考虑 ARM64）。

### 5.2 隐私与安全

- 本地优先，无云端服务、无遥测、无账号体系。
- 用户输入的 API Key 用 Windows DPAPI 加密存储。
- CLI 凭据只读访问，不写入、不上传；不打印完整 token 到日志。
- 诊断日志脱敏；分享前提醒用户检查。
- 仅访问 provider 官方/既定接口，不代理用户请求，不碰对话内容。
- 开源许可证：MIT 或 Apache-2.0（需与复用代码许可证兼容）。

### 5.3 兼容性与健壮性

- Provider 接口属于非公开/易变接口：适配器需灵活解析、独立失败、清晰报错、可诊断。
- 凭据过期/缺失显示明确状态与重新登录指引。
- 任务栏/全屏/DPI/多显示器/系统主题切换适配。
- 自动更新（签名校验）+ 手动检查更新。

### 5.4 分发与增长

- GitHub Releases（便携 zip + 安装包）、winget、scoop，后续 Chocolatey。
- README 首屏：GIF/截图、支持矩阵、与竞品的体积/内存/启动对比表、关键词优化（AI usage monitor、Claude Code usage、Codex quota、API balance、taskbar widget、DeepSeek 余额等）。
- 首发渠道：V2EX、小众软件、少数派、HelloGitHub、B站/小红书演示视频、Reddit r/rust 等。
- 中文优先，英文同步。

---

## 6. 技术架构建议

- 语言/工具链：Rust 1.99.1（本机已装 cargo/rustc/git/winget）。
- Cargo workspace：

```
agentmochi-core       领域模型、adapter trait、配置、DPAPI 凭据、HTTP(reqwest+rustls)、预测引擎、历史(SQLite)
agentmochi-adapters   各家 provider 实现 + 声明式 manifest
agentmochi-windows    Win32 托盘 + 任务栏原生组件 + 弹出面板 + Toast + AI 娘窗口
agentmochi-ui         仪表盘/设置（egui，按需打开）
agentmochi-cli        status --json 等
```

- 已定技术选型：**Win32 任务栏组件 + egui 仪表盘**；纯 Rust，不用 Tauri/WebView2。
- 异步运行时：tokio；HTTP：reqwest + rustls（避免 OpenSSL 依赖）。
- 凭据：DPAPI（windows crate / windows-sys）。
- 状态流：适配器轮询 → `ProviderSnapshot` → 紧急度/活跃度计算 → 任务栏视图模型 / AI 娘状态事件 / 仪表盘 / CLI。
- 任务栏实现要点：无边框置顶工具窗口（不抢焦点、不进 Alt+Tab、不在任务栏占按钮），或嵌入任务栏；Direct2D/DirectWrite 或 GDI 绘制；仅数据变化重绘。
- 配置/数据目录：`%APPDATA%\AgentMochi\`（config.json / 加密凭据 / 历史数据库 / skins）。

---

## 7. 版本规划（细粒度，不急于 1.0）

### 7.1 版本号规则

- 采用 `0.0.x` 小步快跑：**每个可运行、可发布的增量就递增一次第三位**（0.0.1、0.0.2……），每次都打 tag、写 CHANGELOG、发 GitHub Release（哪怕只是 alpha 预发布）。
- 不做“功能大跃进式跳版本”；`0.0.x` 阶段允许配置格式/接口变动，但需在 CHANGELOG 写明。
- **0.1.0** 只在“MVP 功能完整且稳定可用”时发布（约对应 0.0.20 之后）；此后用 `0.1.x` 修 bug、`0.2.0` 加功能。
- **1.0.0** 只在长期稳定后发布（建议至少 6 个月公开迭代、配置/CLI 无破坏性变更、核心 provider 覆盖广、社区有实际使用），不设时间表。
- 发布节奏建议：前期每天/每两天一个 0.0.x；功能稳定后按周发版。

### 7.2 0.0.x 路线图

| 版本 | 交付内容 |
|---|---|
| **0.0.1** | 仓库初始化：Cargo workspace、目录结构、MIT 许可证、README 占位、GitHub Actions（fmt / clippy / test / Windows build） |
| **0.0.2** | `agentmochi-core`：领域模型（Provider / Account / QuotaWindow / Snapshot）、配置读写、DPAPI 凭据加密存储、单元测试 |
| **0.0.3** | 适配器框架（trait、错误类型、灵活 JSON 解析、诊断信息）+ 国内余额前 3 家：DeepSeek、Kimi、SiliconFlow |
| **0.0.4** | OpenRouter、智谱 GLM（接口待实测）补齐 + `agentmochi-cli status --json` + provider 列表/加 Key 命令 |
| **0.0.5** | Claude Code 额度适配：只读 `~/.claude/.credentials.json` → OAuth usage（5h/7d），statusline 桥接预留 |
| **0.0.6** | Codex 额度适配：`~/.codex/auth.json` → `wham/usage`，本地会话 JSONL `rate_limits` 回退 |
| **0.0.7** | Cursor、GitHub Copilot 适配（凭据来源逐一验证），完成首发 9 家 |
| **0.0.8** | SQLite 历史存储、刷新调度器、429/网络失败退避、脱敏诊断日志 |
| **0.0.9** | 系统托盘图标 + 右键菜单、单实例、开机自启、设置文件落盘 |
| **0.0.10** | 任务栏 widget 雏形：智能模式、chip 绘制（图标+数字+细进度条+状态色）、置顶、告急排序、`+N` 折叠 |
| **0.0.11** | 点击 chip 的弹出面板：各窗口进度条、重置倒计时、余额明细、刷新/切换账号/打开仪表盘 |
| **0.0.12** | 任务栏模式扩展：安静、固定、点阵；轮播（间隔、范围、悬停暂停、告急不轮换、淡入淡出） |
| **0.0.13** | 活跃优先：本地日志 mtime 检测、额度数值变化检测、进程启发式；active 模式；`urgent > active > pinned > carousel` 冲突规则 |
| **0.0.14** | egui 仪表盘 + 设置界面（provider/账号/阈值/任务栏/外观/语言），中英文文案 |
| **0.0.15** | 消耗速度预测（"23 分钟后用完"）、重置时间线、阈值 Toast 提醒（冷却/去重） |
| **0.0.16** | AI 娘提醒模块核心：状态机（normal/warning/depleted/recovered/error）、阈值触发、Win32 分层窗口、原创 AI 娘形象、冷却与静音 |
| **0.0.17** | 皮肤包加载器（skin.json + PNG/WebP 帧/精灵图）、定位/多显示器/DPI、全屏与勿扰检测、皮肤管理界面 |
| **0.0.18** | 多账号管理、一键切换 Claude Code/Codex 账号配置（带确认流程） |
| **0.0.19** | 中转站接入（New API / Sub2API / One API）+ 自定义 HTTP JSON 适配器 |
| **0.0.20** | 打包与发布：便携 zip、NSIS 安装包、winget、自动更新（签名校验）、README/截图/GIF/竞品对比表、性能实测报告 |
| **0.1.0** | 首个 MVP 稳定版：冻结配置 schema 与 CLI JSON schema，9 家 provider 稳定，文档完善 |
| **0.1.x** | 修 bug、适配接口变动、小改进 |
| **0.2.0** | 自动切换/failover、悬浮球、全局热键、主题、更多 provider（Gemini CLI、Antigravity、OpenCode Go 等） |
| **0.3.0** | 声明式 adapter SDK / 社区 provider 机制、性能优化、安装体验打磨 |
| **1.0.0** | 长期稳定后的正式版（不设时间表） |

---

## 8. 验收标准（建议）

1. 9 家 provider 至少 7 家在真实账号下返回正确数据，其余给出明确未验证/需登录提示；单家失败不影响其他家。
2. 任务栏 widget 空闲内存 < 20MB、空闲 CPU < 0.5%、安装包 < 5MB（可放宽但需记录实测）。
3. 智能模式在多 provider、多告急、多活跃场景下符合第 4.2 节规则；轮播可暂停、告急不轮换；活跃检测能在 10 秒内识别日志活跃。
4. AI 娘动画播放期间不卡顿，播完 CPU 回落到 0；全屏时不弹；同一状态不重复弹。
5. 凭据落盘为 DPAPI 密文；抓包/日志中无明文 token；无任何遥测请求。
6. `agentmochi status --json` 输出稳定 schema，可被脚本消费。
7. 任务栏/弹出面板/仪表盘在 100%/125%/150% DPI 和多显示器下正常。

---

## 9. 待确认问题与风险

1. **项目名**：已定名 **AgentMochi**（中文昵称"麻薯"），GitHub 无同名项目、crates.io 未占用；上线前仍建议再查一次商标/域名。
2. **接口验证**：GLM Coding Plan 额度接口、Cursor `/api/usage-summary`、Copilot 内部接口、OpenRouter `/credits` 与 `/key` 的选择需实测确认；部分为非公开接口，存在失效风险。
3. **凭据来源**：Copilot 的 Windows Credential Manager 读取、Cursor state.vscdb 读取、Claude/Codex 凭据格式变化需逐一验证。
4. **任务栏实现**：是嵌入任务栏（Shell_TrayWnd/ReBar）还是始终置顶悬浮小窗贴靠任务栏；需评估 Windows 10/11 各版本兼容性。
5. **egui 体积/内存** 是否满足"极轻"卖点，必要时仪表盘改用更轻方案或延迟加载。
6. **AI 娘素材**：各模型角色由谁设计和制作；皮肤包格式细化；避免版权风险。
7. **开源许可证**：MIT 还是 Apache-2.0；适配器实现如参考了 GPL 项目需注意 clean-room。
8. **自动切换账号** 涉及改写 Claude Code/Codex 配置，需明确安全边界与用户确认流程。

---

## 10. 明确不做（v1.0 前）

- 不做代理、不转发请求、不保存对话内容。
- 不做云端账号/同步/遥测。
- 不做安卓/iOS/macOS（Windows 优先；架构上核心可跨平台，后续再议）。
- 不内置官方/同人萌化形象与厂商 logo。
- 不追求首发 119 家 provider；先把 9 家做深做稳，再靠声明式 adapter 扩展。
