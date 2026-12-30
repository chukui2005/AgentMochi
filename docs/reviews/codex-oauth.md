# Codex OAuth 接入验收

2026-12-30，Windows 11 x64。[OpenSpec 清单](../../openspec/changes/add-codex-oauth/tasks.md) · [连接指南](../monitor.md#codex-oauth)

参考 [CodexBar 对原有登录的处理](https://github.com/steipete/CodexBar/blob/main/docs/codex-oauth.md)、[Codex 登录存储说明](https://developers.openai.com/codex/auth/)、[官方客户端的访问令牌结构](https://github.com/openai/codex/blob/main/codex-rs/login/src/token_data.rs)和[用量接口](https://github.com/openai/codex/blob/main/codex-rs/backend-client/src/client/rate_limit_resets.rs)。AgentMochi 只使用已确认的本机文件登录。登录过程和令牌续期由 Codex 负责。

## 界面

虚构账号 Work，824 × 574，100% 缩放。同一连接页对照，未包含真实登录或路径。

| 原本机程序入口 | 当前 OAuth 入口 |
| --- | --- |
| ![原连接页](codex-oauth/before.png) | ![选择 OAuth](codex-oauth/select.png) |

| 中文确认 | English confirmation |
| --- | --- |
| ![中文授权范围和查询间隔](codex-oauth/confirm.png) | ![英文授权范围和查询间隔](codex-oauth/confirm-en.png) |

## 验证边界

全部 OAuth 测试使用临时目录、合成登录、固定时间和内存传输。未读取开发机登录、访问真实用量接口或完成真实账号对账。测试覆盖 HTTP 请求的构造和响应处理，不能证明服务端一定接受特定套餐、地区或登录。

| 场景 | 核对结果 |
| --- | --- |
| 设置页选择 OAuth、取消、单独确认 | 选中和取消均不触发操作。确认一次只发送一次查询任务，不保存读数、绑定、历史或正常调度 |
| 固定接口 | 仅 GET，工作区和授权头标记敏感，普通密钥请求不能选择该地址，重定向和非成功状态不会被当作读数 |
| 窗口和积分 | 保留 5 小时、7 天窗口的实际时长和重置点。丢失积分与有效零值可区分，过期窗口不会被零积分替代 |
| 登录与续期 | 限长 64 KiB。拒绝无效、越界或无法确定归属的文件。同账号令牌轮换时，旧令牌收到 401 则等待下次查询。即使同时续期，成功响应指向其他用户或工作区也会丢弃并暂停 |
| 从旧版升级 | 沿用现有授权来源。回退再升级时取共享记录和已配置账号调度中最晚的限流截止时间。删除受限的旧别名后，仅保留服务等待时间，到期即可查询 |
| 持续监控 | Windows 用户保护下保存指纹。重启后按时刷新，拒绝并发授权第二个别名。读取中撤销、配置变化或旧代次刷新均不能写回 |
| 服务异常 | 暂时缺失或过期按周期等待，重开连接页有恢复指引。超时和异常保留前值。401、403 或归属变化时暂停，429 的等待覆盖所有别名、程序与 OAuth、单次查询、重新授权和刷新 |
| 组合场景 | 工作区切换和 429 同时发生时暂停旧授权。请求中撤销监控只保留服务限流等待。另一别名的单次查询不创建授权，监控列表与实际派发遵守同一等待时间。登录文件、令牌和归属字段均拒绝冒充对象的位置数组 |
| 原有授权 | 已有本机程序绑定无需迁移。程序授权不读取 OAuth 文件，OAuth 授权不检测升级包也不启动程序 |

## 复测

```powershell
cargo test --locked -p agentmochi-adapters --lib codex
cargo test --locked -p agentmochi-cli --lib oauth
cargo test --locked -p agentmochi-cli --lib monitor::runtime
cargo test --locked -p agentmochi-windows --lib settings_window::connections
```

真人复验可在已登录且使用文件存储的测试机，关闭 Codex 后单次读取并与官方用量页核对。另行授权监控，观察重启和同账号续期，再切换工作区核对暂停。只反馈版本、读数是否一致和错误类别，请勿提交登录文件、账号标识或原始响应。
