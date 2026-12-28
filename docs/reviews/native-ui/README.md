# Windows 原生界面验收

[OpenSpec 任务](../../../openspec/changes/archive/2026-12-28-native-windows-ui/tasks.md) · [交互说明](../../summary.md) · [变更记录](../../../CHANGELOG.md)

本地开发构建沿用 0.0.15 版本号。全部截图使用临时 APPDATA、虚构账号及样本。未进行真实余额对账。

## 用量球

![150% 下的实际透明窗口](orb.png)

上图来自 Windows 的 54 × 54 像素分层窗口，位于主任务栏旁。通知区保留独立入口，Windows 控制图标缩放和折叠。大球占用工作区边缘 36 DIP，可能覆盖其他窗口边角。任务栏自动隐藏时，大球随任务栏的可见范围收起。没有启用账号时只保留通知区入口。

![通知区源图标](icons.png)

上图来自 Direct2D 的 32 像素图标缓冲区。列依次为无比例、0、8、50、76 和 100。行依次为正常、预警、紧急和不可用。实际 Shell 二次缩放后的图标没有通过 PrintWindow 取得。运行时只在图标内容变化时替换 HICON，提示文本单独更新。两次间隔两秒的空闲采样均为 10 个 GDI 对象与 8 个 USER 对象。此检查仅覆盖短时空闲。

## 仪表盘

![两个额度窗口和实际时间序列](panel.png)

[悬停数据](hover.png) · [现金余额和充值](money.png) · [重置时间线](resets.png) · [英文单账号](single.png) · [无重置事件](empty.png) · [首次启动](start.png)

Direct2D 与 DirectWrite 在 WIC 位图上按需绘制。DirectComposition 负责用户主动切换时的短过渡，底层窗口始终持有最终图像。系统关闭动画时跳过过渡。图形绘制失败才加载 egui 软件回退。界面没有引入 WebView。当前窗口采用浅色渐变与实色卡片，未实现桌面背景折射。

## 设置与明细

![设置](settings.png)

[任务栏](page1.png) · [提醒](page2.png) · [精灵](page3.png) · [英文设置](en.png) · [账号明细](details.png)

保留原生编辑框、组合框和按钮消息，用 Direct2D 绘制圆角和开关。检查四页 Tab 焦点、七模式下拉、保存校验、关闭、九项精灵菜单和本地皮肤导入与重置。明细保留只读正文和选区，不覆盖用户剪贴板。

[长名称实机选中行](long.png)由可见的列表控件直接采集。此场景下 PrintWindow 没有捕获列表内容，另用窗口 DC 验证实际显示。任务栏自动隐藏测试中，切回单球后固定等待有时早于任务栏展开，最终按任务栏的可见位置与窗口尺寸复核。Release 启动、重复激活、Esc、托盘回调、键盘打开设置与四页切换均通过。

## 缩放对照

实机为 150% 缩放。下表是同一 Rust 绘制入口的离屏渲染，包含过长别名、未知重置时间和 0% 读数。测试覆盖切换账号、窗口、时间线、详情、空账号和键盘命中。未在四台不同缩放的物理显示器上移动窗口。

| 语言 | 100% | 125% | 150% | 200% |
| --- | --- | --- | --- | --- |
| 中文 | [440 px](dpi-zh-100.png) | [550 px](dpi-zh-125.png) | [660 px](dpi-zh-150.png) | [880 px](dpi-zh-200.png) |
| 英文 | [440 px](dpi-en-100.png) | [550 px](dpi-en-125.png) | [660 px](dpi-en-150.png) | [880 px](dpi-en-200.png) |

## 回归结果

- fmt、Clippy 与 372 项工作区测试通过。额外运行 3 项桌面测试。三种精灵预警播放分别约为 5.02、5.03 和 5.04 秒，未改预警触发逻辑。
- 在临时测试窗口实测 DirectComposition 提交，验证无效窗口创建失败后仍可在有效窗口成功提交。减少动画分支用模拟的系统返回值验证，未改动桌面设置。
- 任务栏展开、自动隐藏、旧六种模式、左右键、重复启动和 Esc 均做过 HWND 消息测试。设置焦点与仪表盘 Tab 分开处理，预览脚本覆盖通过消息队列从仪表盘进入设置。
- 损坏的测试快照在明细中显示未知，未显示旧余额。实测只读编辑框能选中并读取文本，另在隔离的 Windows 窗口站中用相同样式的 EDIT 控件验证复制，以免影响现有剪贴板。

## 复验

在仓库根目录执行。桌面测试需有交互式 Windows 会话和本地预警资源。预览会启动独立的临时托盘实例。

```powershell
cargo fmt --all --check
cargo clippy --workspace --locked --offline --all-targets -- -D warnings
cargo test --workspace --locked --offline
cargo test -p agentmochi-windows --locked --offline -- --ignored --test-threads=1
cargo build --release --locked --offline
python -X utf8 scripts/preview-dashboard.py --smoke
openspec validate native-windows-ui --strict
```
