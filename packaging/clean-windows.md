# Windows 11 x64 干净来宾验收

[验收脚本](Test-CleanWindows.ps1) 使用 64 位 Windows PowerShell 5.1 或 PowerShell 7。请在允许运行此可信脚本的环境中使用。脚本不会下载依赖。实装仅限已创建快照、断网、使用本地标准用户的临时 Windows 11 x64 虚拟机，需有 Explorer 桌面。请勿在日常电脑或保留数据的虚拟机上选择实装。

## 本机只读预检

在可信构建机的仓库根目录执行。每个版本目录需包含 `SHA256SUMS`、安装 EXE 和便携 ZIP。

```powershell
.\packaging\Test-CleanWindows.ps1 -Releases .\target\releases
Get-FileHash .\target\releases\v0.0.26\SHA256SUMS -Algorithm SHA256
Get-FileHash .\target\releases\v0.0.27\SHA256SUMS -Algorithm SHA256
```

默认模式只核对包摘要、版本资源、ZIP 结构和内部程序摘要。记录两份清单自身的哈希值，通过可信渠道带入来宾。未给出外部摘要时，`pinned=false` 仅表明本地文件自洽。不要从来源不明的副本获取信任依据。

## 来宾实装

把脚本与两个版本目录复制到来宾本地，保留 `releases\v0.0.26` 和 `releases\v0.0.27` 层级。将下列变量替换为上一步记录的 64 位十六进制摘要。报告路径必须尚不存在。

```powershell
$pin26 = '<v0.0.26 清单摘要>'
$pin27 = '<v0.0.27 清单摘要>'
.\Test-CleanWindows.ps1 -Releases .\releases -Trusted26 $pin26 -Trusted27 $pin27 -RunInDisposableVM -Report .\win11-result.json
```

- 脚本检查来宾型号、权限、进程、应用目录、菜单、自启项和卸载注册。存在旧数据或已有安装时停止。仅在显式实装时向当前来宾用户的 `%LOCALAPPDATA%\Programs\AgentMochi 测试` 安装，使用含空格的中文路径。
- 先安装 v0.0.27，核对菜单、注册信息与程序哈希，启动托盘，确认窗口归属后正常退出。创建未授权的虚构账号，静默卸载，检查程序清理、配置和无关文件保留。测试不涉及真实凭据、联网刷新或 UI 外观验收。
- 来宾系统目录中缺少 `VCRUNTIME140.dll` 时，可省略旧版文件和 `-Trusted26`。此时报告 `upgrade=skipped-no-vcruntime140`，仅验证新版首次安装。若存在该运行库，再测试 v0.0.26 安装和启动、升级至 v0.0.27、回退、重装与卸载。只有 `upgrade=passed` 才代表该分支通过。

保存 `mode=disposable-vm`、`ok=true` 的 JSON 作为对应系统构建的验收记录。失败会返回退出码 1，并在 `failure` 中标记阶段和原因。复制报告后还原快照，避免保留测试配置或失败现场。默认的 `mode=preflight` 不能作为来宾实测证据。
