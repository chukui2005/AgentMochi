# 应用内确认与操作结果

对应 [OpenSpec](../../openspec/changes/use-in-app-prompts/proposal.md)。在 Windows 11 上用合成账号与临时配置验证。用户最需要看清的是正在操作哪个服务、本次会访问什么，以及如何取消。

## 视觉与交互

| 设置里的本地皮肤入口，改动前 | 选择恢复后，改动后 |
| --- | --- |
| ![精灵页和本地皮肤入口](in-app-prompts/before.png) | ![确认恢复 Claude Code 默认皮肤](in-app-prompts/after.png) |

旧版从菜单进入 Windows 消息框。左图只展示原入口。新版确认时保留原窗口尺寸，把焦点交给卡片，避免误操作背后的控件。只用小型双眼标志识别应用，蓝色主按钮写明具体动作。文字提示沿用系统字体，不增加依赖和常驻动画。

| 单次刷新 | 英文界面 |
| --- | --- |
| ![核对单次刷新范围](in-app-prompts/refresh.png) | ![English refresh confirmation](in-app-prompts/english.png) |

![使用虚构错误码的启动提示](in-app-prompts/startup.png)

- 核对中英文设置、详情与启动提示在 100%、125%、150%、200% 的软件绘制。高对比覆盖当前系统颜色映射和两套合成明暗配色，未切换用户主题。
- 在 150% 的隔离桌面上，Esc 取消后仍在详情。直接按 Enter、取消、关闭、隐私切换都没有提交查询。两次连续点击确认只入队一次。打开单一账号、显示确认卡、关闭窗口后，读取系统窗口标题均只包含产品和页面名。使用本地测试队列，未读取凭据或发出服务请求。
- 同一账号仅更新读数时保留确认。切换账号、别名、授权内容、可用状态、语言或隐私时丢弃旧确认。设置中取消恢复保留未保存草稿。
- 模拟本地皮肤任务成功与失败，验证同时只执行一次写入，关闭时回收工作线程。结果只携带服务和成功标记。写入成功只校验关联包，失败或没有对应包时跳过。用户已要求的完整校验仍照常执行。未选择真实文件、覆盖现有皮肤或更改登录启动项。
- 应用内信息窗能按 Esc 或关闭按钮退出，重开复用窗口句柄，关闭释放文字和绘图表面。测试中设置和详情各静置 1 秒，没有重绘和计时器活动。
- 隔离探针绕过真实通知区注册。向托盘发测试消息打开关于，同时打开并关闭仪表盘，然后在同一个信息窗中模拟自启项冲突。再让测试设置子进程在建窗前退出，核对提示能关闭且仪表盘仍可使用。另测管道截断与正常关闭。
- Windows 继续负责文件选择、右键菜单及系统安全界面。没有再次测试真实 Explorer、跨屏移动或在线安装。验收使用未签名的本地构建。

## 资源对照

Windows 11 专业版 26200，AMD Ryzen 7 7840H，Rust 1.99.1，x64 Release。同机主程序从 15,144,448 字节变为 15,175,168 字节，8 个外置皮肤包合计 168,343,172 字节，未改动。

| 状态 | 改动前私有工作集 MiB | 改动后 MiB | 改动前 CPU | 改动后 CPU |
| --- | ---: | ---: | ---: | ---: |
| 托盘空闲 | 1.39 | 1.36 | 0.0000% | 0.0000% |
| 仪表盘 | 4.82 | 4.87 | 0.0316% | 0.0000% |
| 设置窗口 | 23.95 | 23.91 | 0.0308% | 0.0901% |
| 关闭设置后 | 3.94 | 3.16 | 0.0000% | 0.0000% |

文件大小按正常构建测量。对照基线为近期消耗功能的 `fbab110` 本机测量。资源对照使用另编译的隔离探针，空账号、临时配置，替换 Shell 通知区注册并用测试消息打开设置与提示窗口，不占用正在运行的任务栏实例。每种状态等待 1.6 秒后按 500 毫秒间隔采样 3 秒，私有工作集取中位数，CPU 按全机归一化，设置含子进程。零值表示短窗口内未观测到可计量的 CPU 时间。未测九账号长时轮询或 Explorer 合成开销。

## 复查方式

使用临时账号和隔离桌面，不向真实服务发请求。除以下命令外，还在隔离桌面运行了默认跳过的 `details::tests::desktop_panels_smoke` 和 `panels::dialog::tests::desktop_information_window`。资源探针只用于本机验收。

```powershell
cargo +stable fmt --all -- --check
cargo +stable clippy --workspace --all-targets --locked --offline -- -D warnings
cargo +stable test --workspace --locked --offline
cargo +stable test --locked --offline -p agentmochi-windows --features text-marks --lib icon::tests
python -B -m unittest discover -s packaging -p 'test_*.py'
python -B scripts/check-doc-links.py --staged
openspec validate --all --strict
```
