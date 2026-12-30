# Proposal

## Why

系统时间回拨会让未来采样的余额和额度看起来仍然有效。[PR #12 的评审](https://github.com/chukui2005/AgentMochi/pull/12#pullrequestreview-6549984060)还指出，Claude 后台读取可能误写失败记录，导致时钟恢复后仍需等待退避结束。

## What Changes

- 仅在采样时刻至两个刷新周期结束的闭区间内认可读数的新鲜度，保留原时间和数值。
- Claude 到期读取时遇到未来样本，保留快照和失败计数，按正常周期再试。损坏或真正过期的样本沿用原规则。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `provider-access` 增加时钟回拨时的读数与等待规则。

## Impact

影响 CLI 状态、摘要、Claude 桥接和监控调度。沿用现有配置和数据格式，不改变系统时钟或发布版本。
