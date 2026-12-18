# 系统托盘与登录自启（0.0.8）

[返回需求导读](README.md) · [构建说明](build.md)

使用 `agentmochi tray` 启动托盘。自 v0.0.7 起，托盘会按账号执行[已授权的后台采集](monitor.md)。登录自启只控制托盘启动，后台查询权限单独管理。未授权账号不会自动联网或解密。退出托盘会停止本次调度，下次启动后已有授权仍生效。

v0.0.8 默认在主屏任务栏旁显示[额度摘要](summary.md)。运行 `agentmochi summary hide` 可单独隐藏摘要，托盘和已经授权的采集会继续运行。

## 启动

推荐从仓库根目录以隐藏窗口方式启动：

```powershell
Start-Process -FilePath .\target\release\agentmochi.exe -ArgumentList tray -WindowStyle Hidden
```

也可在终端显式运行 `& .\target\release\agentmochi.exe tray`。程序使用原生 Win32 隐藏顶层窗口并尝试脱离控制台，但不保证控制台子系统启动时不会短暂闪窗。同一登录会话只保留一个托盘实例；重复启动会直接退出，不添加第二个图标。

## 菜单与行为

右键托盘图标（悬停提示 `AgentMochi（麻薯）`）：

- **关于 AgentMochi**：显示当前版本、托盘范围与限制。
- **登录时自动启动**：勾选状态反映当前用户启动项的实际状态。仅在点击时写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `AgentMochi` 值，命令为带引号的当前 exe 绝对路径加 ` tray`。若同名值由其他程序写入或格式异常，不覆盖、不删除并提示冲突。关闭自启只能通过当前程序菜单取消勾选，不要手动修改或删除同名值。
- **退出**：移除图标并结束托盘进程。

其他行为：

- Explorer 重建任务栏时自动恢复图标；重复通知不重复添加。
- 通知区域未就绪时有限重试（约 10 秒），仍失败则以退出码 1 退出，不留下无图标进程。
- 退出时清理托盘图标、窗口、定时器和互斥量。

## 限制

- 右键菜单提供关于、登录自启和退出。查询额度请使用 `agentmochi status --json`。
- 如需持续停止某账号的后台采集，执行 `agentmochi monitor disable <id>`。
- 同一登录会话单实例；不同 Windows 用户/会话可各自运行。
- 图标固定 32×32，由系统缩放；界面为中文。
- 登录自启仅支持当前用户 HKCU Run 的 `REG_SZ`，命令上限 260 字符；路径过长、写入失败或同名冲突时不会修改注册表。

## 验收

离线测试（不启动真实托盘、不访问真实注册表）：

```powershell
cargo test -p agentmochi-windows --locked --offline
cargo test -p agentmochi-cli --locked --offline
```

完整检查（Windows，独立构建目录）：

```powershell
& .\scripts\Test-DshWorkspace.ps1 -Release
```

人工验证（仅在一次性测试机/测试账户执行）：

1. 用上面的 `Start-Process` 启动，确认出现托盘图标和提示；右键核对菜单项。
2. 打开“关于”确认显示当前版本与限制说明。
3. 再次启动，确认只保留一个图标且第二个进程退出。
4. 点击“登录时自动启动”开启/关闭，确认菜单勾选与实际启动项一致。
5. 在测试机重启 Windows 资源管理器，确认图标恢复且入口唯一。
6. 通过菜单“退出”，确认图标消失、进程结束；再次启动正常。

## 回退

- 右键托盘图标选择“退出”；进程无响应时可在测试机任务管理器中结束 `agentmochi.exe`。
- 关闭登录自启请从原路径启动本程序托盘，在菜单取消“登录时自动启动”；不要手动删除同名注册表值。
- 不再使用本版本时，先按上述方式关闭自启，再停止使用托盘入口即可；不会改动配置、凭据或历史数据。
