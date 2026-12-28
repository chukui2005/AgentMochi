## Why

同一条用量预警同时触发 Windows 通知与精灵。系统横幅覆盖右下角动画，用户关掉横幅时可能已经错过动作。

## What Changes

- 成功展示精灵后取消该条 Windows 通知。缺少可播放皮肤或未启用精灵时仍尊重系统通知开关。
- 暂缓其他账号的文字提醒，避免同一批消息遮挡动画。保留恢复、查询错误、隐私和免打扰规则。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `alert-delivery` 规定同一条提醒的呈现优先级及失败回退。

## Impact

Windows 托盘派发、精灵首帧确认、提醒说明和测试。无需变更系统通知设置、账号或皮肤包。
