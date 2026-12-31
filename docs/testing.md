# 本地检查与 PR 验收

从仓库根目录运行，环境见 [Windows 构建](build.md)。日常使用 Python 3.11+、Git 和 Rust stable。打包脚本测试需要 `python -m pip install -r packaging/requirements.txt`。验证规格时使用已安装的 OpenSpec，缺少工具时通过 npx 获取 2.4.1。

## 日常命令

```powershell
python -B scripts/check.py
```

先看范围可加 `--plan`。脚本在本地查找 `upstream/main`、`origin/main`、`main`，取第一个存在的引用与当前提交的共同祖先。开始工作前更新对应引用。需要其他基准时用 `--base REF`。找不到基准会报错。没有差异和补测时会说明未执行测试。

| 目的 | 命令 |
| --- | --- |
| 查看当前分支与未提交改动的检查范围 | `python -B scripts/check.py --plan` |
| 只比较未提交改动 | `python -B scripts/check.py --base HEAD` |
| 同时补测更新状态和 CLI 子进程 | `python -B scripts/check.py --extra core:lib:update:: --extra cli:cli:version_matches_package` |
| 补测数据库和安装器交接 | `python -B scripts/check.py --extra core:history --extra windows:lib:installer::` |
| 离线检查，纯单元测试最多两个线程 | `python -B scripts/check.py --offline --threads 2` |
| 审核实际暂存的文档与链接 | `python -B scripts/check-doc-links.py --staged` |
| 独立复验整个工作区 | `python -B scripts/check.py --all` |

补测写成 `包名:目标[:用例名片段]`。省略包名前缀 `agentmochi-`。目标是 `lib`、`bin` 或集成测试文件名去掉 `.rs`。名称片段在目标内做区分大小写的子串匹配。重复匹配取并集。包、目标或片段不存在，或只命中原有忽略项时，执行返回非零。`--plan` 只展示选择，不执行编译和用例名核对。

## 怎样选择测试

- 分支、已暂存、未暂存和未跟踪文件一起考虑。改名同时检查旧路径。独立集成测试按目标选择。已核对的测试模块按模块选取，共用的 OAuth 样例会连同监测消费者一起测试。
- 产品源码按包和反向依赖验证。核心公共代码可能影响整个工作区。锁文件、工作流、选测逻辑和未知输入会扩大范围。整包验证 Windows 时另验 `text-marks` 图标构建。只改独立测试模块或仅按名称补测时，不额外编译该特性。
- 仅改文档时检查链接，包含未被 Git 忽略的新 Markdown 文件。`--staged-docs` 只查暂存的文档。修改规格同时做严格校验。打包代码触发 Python 测试。发布清单公钥等嵌入式输入触发全量检查。
- 涉及外部程序、运行时资源、数据库、凭据写入或安装交接，先核对清单，再用 `--extra` 补足消费方。桌面、真实登录、安装与回退等人工场景仍单独验收。禁止将个人凭据交给测试。

格式、Clippy、链接、规格按需并行。默认最多四个单元测试线程，数据库、Git 和 CLI 进程共用一个串行通道，桌面与浏览器另用一个串行通道。每组使用临时用户目录。每种构建配置从 Cargo 获取一次当前测试程序，先列清单再分组执行。文档测试交由 Cargo。DSH 保留 [独立离线目录](agent/collaboration.md)，不直接交接可执行文件。

## CI 与覆盖率

同一 PR 版本只运行一次 Windows 工作流。合入主分支或手动验收时独立运行。GitHub 要求 `check` 与 `package` 都通过。获准发布后，版本标签只触发[签名核验和交付](../.github/workflows/publish-release.yml)，复用主分支的已测文件。

- `check` 对全量使用同一轮执行产生的 Rust 和 Python 覆盖数据。默认构建、CLI 子进程和文字图标使用各自的原始记录，合并后计算 Rust 行覆盖率。Python 汇总开发脚本和打包脚本。两种语言分别统计，不直接平均百分比。
- 原有工作流没有数值门槛。需要复现已有团队标准时可传 `--min-rust-lines` 和 `--min-python-lines`，范围 0–100，按未四舍五入的合并结果判断。空报告、清单缺失或重复、命令失败均会中止检查。
- `package` 在独立的 Windows 环境构建静态运行库版本，验证未签名安装包、便携包和 WinGet 清单。主分支推送和主分支手动运行保留七天候选包。PR 产物不得进入签署步骤。详见[打包说明](../packaging/README.md)。

需要在本机复现 CI 时运行以下命令。覆盖率命令已经包含全量测试，无需事先运行 `--all`。

```powershell
rustup component add --toolchain stable llvm-tools-preview
python -m pip install -r packaging/requirements.txt -r scripts/requirements-tests.txt
python -B scripts/check.py --coverage --staged-docs
```

成功后在 Cargo 目标目录的 `checks/local/results.json` 或 `checks/coverage/results.json` 查看各阶段耗时、目标、特性、用例及忽略项。覆盖率目录还包含 `rust-lines.json` 和 `python.json`。PR 的报告在工作流页面保留七天。比较耗时应固定机器、代码、缓存和编译选项，避免把并行任务相加当成等待时长。

`rust-lines.json` 以仓库相对路径为键。`covered`、`count` 和 `percent` 沿用 LLVM 行统计。`missed_regions` 列出没有命中的代码区域。若同一源码位置编译成多个实例，其中只有部分命中，位置会列在 `partial_regions`。每项依次是起始行、起始列、结束行、结束列。比较同一源码、编译器和特性时，先核对用例清单和文件计数，再对照区域。同一行可含多个区域，不能用条数换算行覆盖率。

多个工作树可以先后使用同一 Cargo 目标目录。覆盖率构建按工作树和编译包装器内容区分缓存，第三方依赖继续复用。每轮报告会写到同一个 `checks/coverage` 目录，跨工作树比对前先另存报告。

实测基线与故障验证见[测试流程验收](reviews/test-performance.md)，异步分支复现见[覆盖率差异排查](reviews/async-coverage.md)。
