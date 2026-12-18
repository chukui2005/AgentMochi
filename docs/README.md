# AgentMochi · 麻薯｜Windows 版产品需求

**评审稿 · 0.1.0**　[版本路线图](../ROADMAP.md) · [系统托盘](tray.md) · [任务栏摘要](summary.md) · [账号明细](panel.md) · [后台采集与历史](monitor.md) · [原始简报](agentmochi-requirements.md) · [提案](../openspec/changes/add-agentmochi-windows-mvp/proposal.md) · [设计](../openspec/changes/add-agentmochi-windows-mvp/design.md) · [开发任务](../openspec/changes/add-agentmochi-windows-mvp/tasks.md) · [接入核验](providers.md) · [发布验收](acceptance.md)

**接入调研更新（2026-12-16）**　[九家官网与开源实现对照](provider-research.md)记录了可用来源和验证顺序。硅基流动中国站旧接口已停服，Cursor 个人额度来源待确认。原稿的接入路径和排期需结合调研结果评估。

## 产品判断

值得做。最有价值的时刻是开发者准备开始一次长任务，想知道当前账号的额度能否撑到下次重置。把短周期、周额度和 API 余额放在一起有用，前提是用户知道读数属于哪个账号、何时更新、为什么告急。

**建议先验证一条完整体验。** 用一个订阅账号和一个余额账号做原型，先跑通采集、常显、告急、查看原因和恢复。再用九家真实账号验证覆盖面。这样能提前发现任务栏空间、信息误读和动画打扰问题。九家稳定版目标保持不变。

## 一次典型使用

1. 开发者添加工作订阅与个人 API 账号，在授权前看到数据来源与访问范围。首次刷新失败时看到原因和重试入口。
2. 工作账号短周期剩 62%，周额度剩 18%。任务栏显示周额度 18%。悬停可见两个窗口及重置时间。
3. 个人 API 余额从 ¥12 跌至 ¥4，越过用户设置的 ¥5 警告线。此时两个账号都在告急，首格显示“2 个告急”。角色仅提示本次变化。
4. 点击展开后，用户看到两条不同原因。用户可以查看备用账号、去服务方处理或静音。切换查看不会改变编程工具实际使用的账号。
5. 充值到账后，余额告警解除，周额度仍保留。等新样本证实周额度也恢复后，任务栏回到原顺序。

## 评审结论与建议

| 议题 | 本稿采用的规则 | 依据 |
|---|---|---|
| 发布 | 7 家实测通过可发覆盖预览版，9 家通过才发 0.1.0 | 本次确认 |
| 置顶冲突 | 默认告急优先，必要时临时替换，解除后恢复 | 本次确认 |
| 账号切换 | 0.0.18 仅切换麻薯查看对象。外部配置写入单独评审 | 分析建议，避免误改计费账号和中断会话 |
| 阈值 | 统一按剩余值，20% 和 5% 含边界。已用 90% 等价于剩余 10% | 分析建议，消除方向歧义 |
| 预测 | 早于重置用完归紧急，仍显示真实剩余。过期值不参与计算 | 分析建议，解决原稿两级重复 |
| 提醒与计数 | 首次采样只建立基线，告急按账号计，折叠按服务计 | 分析建议，减少启动打扰 |
| 默认参数 | 刷新 3 分钟，超过两周期过期，预测观察 30 分钟，冷却 30 分钟 | 待通过试用校准 |

## 按用户问题查规格

| 用户问题 | 行为规格 | 原稿章节 |
|---|---|---|
| 哪个数字可信，失败后怎么办？ | [额度快照](../openspec/changes/add-agentmochi-windows-mvp/specs/quota-snapshots/spec.md) | 4.1、5.3 |
| 密钥放在哪，换账号影响谁？ | [账号与隐私](../openspec/changes/add-agentmochi-windows-mvp/specs/account-privacy/spec.md) | 4.5、5.2 |
| 哪家会出现在任务栏？ | [六种显示模式](../openspec/changes/add-agentmochi-windows-mvp/specs/taskbar-display/spec.md) | 4.2、4.3 |
| 何时提醒，怎样避免打扰？ | [风险和角色](../openspec/changes/add-agentmochi-windows-mvp/specs/quota-alerts/spec.md) | 4.4、4.6 |
| 如何查趋势、设参数、接脚本？ | [仪表盘和 CLI](../openspec/changes/add-agentmochi-windows-mvp/specs/usage-reporting/spec.md) | 4.3、4.7、4.8 |

## 版本边界

按[原稿 §7](agentmochi-requirements.md)逐个发布可运行的 0.0.x 增量，保留标签、CHANGELOG 与预发布记录。早期工程构建明确标注实际覆盖。0.1.0 冻结配置和 CLI 契约。0.1.x 优先修复适配问题。

0.2.0 候选包括外部账号切换、故障转移、悬浮球、主题、热键和更多服务。0.3.0 再评估社区适配器 SDK。1.0 无固定日期。暂不做移动端、跨平台客户端、云同步、遥测或请求代理。

竞品规模、名称可用性、接口支持和性能排名均未核实。首发前确认许可证、素材授权与分发渠道。公开宣传仅使用可复现数据。

## 维护方式

在 Git 仓库根目录执行。开发进度以本仓库的 OpenSpec 任务表为准。外部 docs 目录是迁移前的备份。

```powershell
openspec list --json
openspec validate add-agentmochi-windows-mvp --strict
```
