# resident-runtime Specification

## Purpose

保证 Windows 上的常驻监控可以反复展示和关闭界面，在切换隐私状态、账号和凭据时守住数据边界，并用同机、同负载的版本对照记录资源使用与已知限制。

## Requirements

### Requirement: Measure sustained use
每次驻留复审 SHALL 在相同设备上以相同样本比较基线和候选 Release，明确区分后台服务、窗口及实际系统托盘。

#### Scenario: Nine local accounts
- **WHEN** 九个虚构账号在默认刷新间隔下预热两分钟，随后连续采样十分钟
- **THEN** 记录进程 CPU、私有工作集、提交量与句柄的时序、峰值和首末变化，说明网络、界面和设备范围

### Requirement: Release temporary resources
程序 SHALL 在界面关闭、精灵播放结束或中途取消时停止对应工作，释放临时绘制资源，允许再次打开。

#### Scenario: Repeated window lifecycle
- **WHEN** 用户重复打开和关闭仪表盘与设置
- **THEN** 关闭后没有残留的设置子进程或持续活动的界面定时器，并可再次打开

#### Scenario: Sprite ends or is dismissed
- **WHEN** 五秒高清精灵播放结束或提前停止
- **THEN** 精灵不可见，播放定时器停止，解码及绘制资源释放

### Requirement: Keep sensitive content scoped
隐私模式 SHALL 屏蔽受保护的账号及用量信息。凭据必须绑定其所属账号或站点，诊断、日志和导出不得写入密钥或上游原文。

#### Scenario: Privacy changes during an operation
- **WHEN** 界面已打开或后台结果仍在返回时启用隐私模式
- **THEN** 不再向当前界面展示受保护的读数、账号或临时输入

#### Scenario: Credentials and error reports
- **WHEN** 用户从另一个账号读取绑定凭据，或服务失败且响应包含测试标记
- **THEN** 跨账号读取被拒绝，错误提示和诊断仅保留必要分类，导出不包含凭据或响应标记

### Requirement: State verified environments
本地 Beta SHALL 标注已验证的系统版本、产物大小、安装回退结果和环境缺口。

#### Scenario: One Windows 11 display
- **WHEN** 只在 Windows 11 单屏环境复验
- **THEN** 记录实测边界，不把模拟测试计作独立系统、跨屏或真实账号验收
