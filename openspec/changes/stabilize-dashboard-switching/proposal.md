## Why

仪表盘切换账号或趋势指标后会短暂重新看到上一页。用户无法确定当前读数属于哪个账号。

## What Changes

- 在离屏完成新页面后只提交当前画面，取消叠加上一页的整窗淡出。
- 核对账号、趋势、时间线及缓存重建路径，保留系统背景和软件绘制回退。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `native-quota-presentation` 要求一次操作只显示选定的内容。

## Impact

仪表盘绘制及 Windows 图形依赖。账号、任务栏展示偏好、精灵和历史数据格式保持不变。
