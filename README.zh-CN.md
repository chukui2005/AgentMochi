<p align="center">
  <img src="docs/assets/readme/agentmochi.svg" width="72" height="72" alt="AgentMochi" />
</p>

<h1 align="center">AgentMochi</h1>

<p align="center">
  <strong>还剩多少 AI 额度，什么时候重置？在 Windows 任务栏看一眼就知道。</strong>
</p>

<p align="center"><a href="README.md">English</a> · 简体中文</p>

<p align="center">
  <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/AgentMochi-v0.0.22-windows-x64-setup.exe"><strong>下载 Windows x64 安装版</strong></a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/AgentMochi-v0.0.22-windows-x64.zip">便携版 ZIP</a>
  · <a href="https://github.com/chukui2005/AgentMochi/releases/tag/v0.0.22">v0.0.22&nbsp;开发预发布</a>
  · <a href="docs/getting-started.zh-CN.md">快速上手</a>
</p>

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-reduced-motion: no-preference)" srcset="docs/assets/readme/workflow-mobile-zh.webp" />
    <source media="(max-width: 600px)" srcset="docs/assets/readme/dashboard-zh.webp" />
    <source media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/readme/workflow-zh.webp" />
    <img src="docs/assets/readme/overview-zh.webp" width="920" alt="带橙色 Claude 图标的任务栏用量球，上半环从 72% 缩到 15%，下半环保持 49%。Claude 精灵在右下角打了个哈欠，随后单击用量球打开仪表盘，查看用量趋势。" />
  </picture>
</p>

<p align="center">
  <sub>Claude Code 用量球的上半环显示 5 小时剩余额度，下半环显示 7 天剩余额度。触发预警时，精灵出现 5 秒。</sub><br />
  <sub>模拟数据 · <a href="docs/assets/readme/workflow-zh.webp">查看任务栏演示</a> · <a href="docs/assets/readme/overview-zh.webp">查看静态图</a> · <a href="docs/getting-started.zh-CN.md#试用精灵">安装精灵</a></sub>
</p>

准备让编程助手跑一个长任务？把鼠标移到任务栏用量球上，先看还剩多少、何时重置。单击打开仪表盘，切换查看 **Claude Code、OpenAI Codex、GitHub Copilot** 的额度，或核对 **DeepSeek API** 余额。AgentMochi 使用 Rust 与 egui 开发。

## 先试试精灵

打开**设置 → 精灵**，找到喜欢的角色，点**安装**。无需账号就能从**预览**中选择打哈欠、失力或惊讶。每段 5 秒，播放后精灵就会消失。

**自选安装**可以一次勾选多套，下载前会显示总大小。有了有效的用量读数，应用还会推荐对应的精灵。安装皮肤不会开启后台监控。[查看八套精灵和预警支持范围](docs/skins.md) · [查看设置截图](docs/releases/sprites-zh.png)

## 第一次查看额度

1. 先从托盘退出旧版。运行**安装版**（4.33 MiB）后从开始菜单打开，或解压**便携版**（5.64 MiB）并双击 `agentmochi.exe`。
2. 点击**添加账号**，选择服务，取个容易辨认的名字，例如「工作」。使用密钥的服务还需填写 API Key。
3. 打开**设置 → 连接与授权**，核对目标地址或本机登录账号，授权测试一次。需要自动采集时，再单独开启该账号的后台监控。

**当前为开发预发布。** 接入逻辑已用离线样本测试，[真实账号对账](docs/providers.md)进度为 **0/9**。Windows 可能提示未知发布者，请按[校验步骤](docs/getting-started.zh-CN.md#校验下载文件)核对 [SHA256SUMS](https://github.com/chukui2005/AgentMochi/releases/download/v0.0.22/SHA256SUMS)。

## 哪些数据能查

| 服务 | 可查看的内容 | 数据从哪里来 |
| --- | --- | --- |
| Claude Code | 5 小时、7 天额度和重置时间 | 配置 `statusLine` 桥接后，读取本机样本 |
| OpenAI Codex | 各时间窗口的剩余额度、积分 | 可反复手动查询，每次确认已登录的 `codex.exe`，暂无自动监控 |
| GitHub Copilot | 套餐剩余量、重置日期 | 用兼容的 `copilot-runtime.exe` 单次查询 |
| DeepSeek、Kimi（月之暗面） | 各币种的 API 余额 | 使用已保存的密钥测试，可另行开启监控 |
| 智谱 GLM | 中国站个人版 Coding Plan 用量 | 通过密钥查询，保留套餐原始单位 |
| OpenRouter | 单个 Key 的限额、账号点数 | 默认查询 Key，账号点数可用命令行单独查询 |
| New API、One API、Sub2API、自定义 HTTPS | 中转站余额或额度，按站点单位显示 | 每次核对目标后手动刷新 |

Cursor 和硅基流动中国站目前仅支持本地账号记录。详见[逐项接入说明](docs/getting-started.zh-CN.md#连接服务)。

## 安排下一次任务

- **等哪一个账号重置？** 时间线按本地时间排列未来 24 小时的重置点。用量节奏会对比已用额度和已过时间。
- **最近用了多少 Token？** 导入 `ccusage` 每日 JSON 报告，查看 7 天和 30 天汇总。[日报](docs/releases/statistics.png)中，缺报与实际用量为零分开标记。
- **下次什么时候续费？** 记录月付或年付订阅，按币种查看月均开销，提前收到续费提醒。
- **马上要共享屏幕？** 开启隐私模式，在任务栏、面板和新提醒中隐藏账号名称与金额。

## 自启与数据

**设置 → 通用 → 登录 Windows 时启动**控制托盘自启。后台监控和每日更新检查各自开启。密钥由当前 Windows 用户的 DPAPI 保护，安装版与便携版共用本机数据。切换查看账号只影响面板显示，服务商的登录和扣费账号保持原样。

用量球中心显示当前服务的图标。九个图标随程序安装，无需联网加载。精灵动画由你按需下载。AgentMochi 是独立项目，与所列服务商无官方关联。

## 文档与开发

[使用指南](docs/getting-started.zh-CN.md) · [安装、更新与回退](docs/releases/distribution.md) · [文档目录](docs/README.md) · [路线图](ROADMAP.md) · [版本记录](CHANGELOG.md)

在 Windows x64 上准备 Rust stable MSVC 工具链、Visual Studio C++ 生成工具和 Windows SDK，然后从仓库根目录运行以下命令。

```powershell
cargo build --release --workspace --locked
.\target\release\agentmochi.exe --version
```

[构建与测试](docs/build.md) · [反馈问题](https://github.com/chukui2005/AgentMochi/issues) · [Apache-2.0 许可证](LICENSE) · [第三方声明](docs/licenses.md)
