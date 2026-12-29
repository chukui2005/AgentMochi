## Context

Windows 11、主屏 150%、任务栏自动隐藏。用户手动悬停时，系统提示实际在任务栏上方。UI Automation 从整个 Shell_TrayWnd 读取到的 Xaml_WindowedPopupClass 却覆盖了任务栏前 1706 像素。上一个应用按钮右缘在 1413，旧算法将可用区右端压到 0 并报告 Occupied。同一时刻直接读取任务栏 XAML 容器仍能得到正确的 36 像素入口。

## Goals / Non-Goals

把临时弹层与任务栏按钮分开测量，保留通知区与原生邻居的硬性边界。无需检测鼠标是否压在特定坐标上，不延长扫描宽限期，不写入系统偏好。

## Decisions

- 以 Explorer 自有、边界与任务栏一致的 XAML 容器测量应用按钮。没有合格容器的展开态沿用兼容路径，过滤明确的窗口化弹层宿主。收起态继续要求完整按钮与同一宿主。
- 原生通知区和其他进程的子窗口仍按实际矩形参加避让与落位复核。参考 [BatteryHub v3.1 的控件筛选](https://github.com/ferloom/Wireless-Device-Battery-Monitor/blob/v3.1/src/tray_probe.rs#L634-L663)，保留对未知控件和真实宽窗口的阻挡检查。
- 用实机失效坐标回放，覆盖两次提示、面板打开、左右邻居、同尺寸未知控件以及宽布局。

## Risks / Trade-offs

不支持该 XAML 容器的平台仍需完整任务栏扫描。无法验证位置时保留唯一通知区入口。原有两秒瞬时错误保护保持不变。

## Migration Plan

不用迁移。
