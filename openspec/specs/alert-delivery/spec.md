# alert-delivery Specification

## Purpose

依据最新账号状态派发提醒，限制精灵展示时长，在恢复或受抑制时停止播放。防止队列里已经失效的提醒在用户恢复额度后再次出现。

## Requirements

### Requirement: 按最新状态派发

AgentMochi SHALL 避免重复、误恢复和被抑制事件补发。

#### Scenario: 冷却期内

- **WHEN** 静音、全屏、系统勿扰或自定义安静时段内出现风险
- **THEN** 更新状态，解除抑制后同级不补发，重启后仍有效

#### Scenario: 队列中恢复

- **WHEN** 同一账号在展示前收到更新的恢复或错误
- **THEN** 丢弃旧动画，允许独立文字渠道，其他账号保持独立

#### Scenario: 周期抖动

- **WHEN** Codex 同一窗口重置时间在已知锚点一秒内浮动
- **THEN** 相同风险不因时间抖动重发，新周期仍可触发

### Requirement: 短时精灵

AgentMochi SHALL 仅在有效预警时按配置播放精灵。

#### Scenario: 连续提醒

- **WHEN** 同一窗口已在显示高风险提醒
- **THEN** 低级提醒不覆盖，重复提醒不延长五秒期限

#### Scenario: 完成或中断

- **WHEN** 动画到期、静音或出现抑制条件
- **THEN** 隐藏并停表，不抢焦点或留帧，后续合规预警可再次显示
