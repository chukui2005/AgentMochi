# Design

## Context

`agentmochi-adapters` 通过 Latest API 定位版本，按固定路径读取 `stable.json` 和 `stable.sig`。`agentmochi-core` 在检查锁内验证签名、通道、版本和上次可信记录，设置、命令行及每日检查共用该流程。现有更新页已能展示限流等待时间。

## Goals / Non-Goals

**Goals**

- 解决[提案](proposal.md)中的共享出口限流，使两条路径共用版本、签名及下载校验。
- 不增加托盘计时器。只在已经获准的检查期间访问发布信息。

**Non-Goals**

不添加登录、外部镜像、配置开关、后台下载、密钥轮换或新的发布附件。普通拒绝访问和安装包下载失败仍由原流程处理。

## Decisions

1. 保留正常 API 路径。[BatteryHub v3.1](https://github.com/ferloom/Wireless-Device-Battery-Monitor/blob/v3.1/src/update.rs#L79-L115) 在 403 或 429 后读取官方校验清单。这里复用已有分类，仅对有证据的限流切换。避免把权限问题、网络中断或损坏的 API 回复当作版本信息。
2. 只请求一次[最新附件固定链接](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases#linking-to-the-latest-release) `https://github.com/chukui2005/AgentMochi/releases/latest/download/stable.json`，关闭自动跳转。首跳必须指向本项目的 `releases/download/vX.Y.Z/stable.json`，版本沿用严格解析器。只提取版本号，不把响应给出的地址用作下载参数。后续从代码中的固定路径读取这版清单与签名，避免两次分别解析 Latest 导致跨版本混用。现有下载来源白名单不变。
3. 在检查锁内用独立、限长的本地时间记录遵守[GitHub 等待时间](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit)。只存有效的 Unix 秒值，不写入严格反序列化的 `updates.json`。该提示只能暂时跳过 API，不能选择版本、指定网址或启动检查。失效或不可读时照常检查。
4. 切换只发生在版本发现阶段。临时无法定位备用资源时保留原限流提示。取消、非预期跳转、数据无效、签名错误或版本倒退独立报告。后续没有第三次尝试。校验成功后正常清除失败状态，无需用户关心用了哪个入口。

## Risks / Trade-offs

- GitHub 更改首跳格式可能使备用路径不可用。遇到未知格式停止，绝不接受其他来源。通过真实公开首跳与离线畸形输入分别覆盖。
- 两条路径都依赖 GitHub，可缓解 API 限流，无法解决全站无法访问。保留本地已验证版本和手动下载说明。
- 写入时间提示失败会让下次检查再次使用主通道，不得影响本次签名校验。提示最长一天，防止时钟变化或异常文件长期阻断主通道。

## Migration Plan

主分支只加入未发布改动。旧版忽略附加时间记录，已签署的清单、版本格式及安装文件不变。升级和回退沿用原流程。
