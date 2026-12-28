## Why

用户只需要任务栏用量环。原有多格样式让同一服务在升级和导入后出现不同入口。系统标题栏还重复了工具窗已有的品牌和标题，预留了不能使用的最大化按钮。

## What Changes

- Windows 显示统一为用量环，删除六套旧表现、切换菜单和专属编辑器，兼容历史配置。
- 设置和账号详情共用紧凑页头。保留系统窗口身份、拖动、最小化、关闭与键盘路径。
- 使用 Segoe UI Variable、微软雅黑 UI和按显示器计算的客户区尺寸。

## Capabilities

### New Capabilities

- `ring-only-desktop` 约束单一任务栏入口和共用工具窗。

### Modified Capabilities

- `panel-navigation` 将旧模式选择场景改为单环偏好和语言选择。

## Impact

影响任务栏展示、Windows 面板、偏好兼容和使用文档。保留原有账号、授权、读数、提醒与导入导出结构。

**BREAKING** 移除 `summary` 的 `mode`、`slots`、`fixed`、`carousel` 子命令和对应的 `settings set` 参数。为兼容 v1 脚本，`settings show --json` 保留旧字段，只读返回其值。保留独立的活动检测、置顶、隐藏、告急开关和导出格式。无新依赖，不发布版本。
