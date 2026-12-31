# 参与 AgentMochi

[English quick start](#english-quick-start) · [Windows 构建](docs/build.md) · [OpenSpec](openspec/specs/) · [提交问题](https://github.com/chukui2005/AgentMochi/issues)

欢迎修复问题、改进文档和核对服务读数。核对用量无需编译，按[服务核对说明](docs/providers.md#verify-providers)提交脱敏结果即可。报告问题时请写明应用版本、Windows 版本、复现步骤、预期和实际结果。

## 从分支开始

所有改动都通过 Pull Request（PR）进入 `main`，包括维护者提交的文档和紧急修复。[主分支规则](https://github.com/chukui2005/AgentMochi/rules/30695112)禁止直接推送、强推和删除 `main`，没有绕过名单。普通 PR 合并后不发版。

已有写权限的贡献者可以在干净的工作区执行以下命令。外部贡献者请先 Fork，把自己的仓库设为 `origin`，再将原仓库添加为 `upstream`。下面前两行的 `origin` 在 Fork 场景下换成 `upstream`。

```powershell
git fetch origin main
git switch --no-track -c docs/clarify-setup origin/main
git status --short --branch
```

- 一个分支处理一个问题。按内容命名，例如 `fix/settings-import`、`feat/reset-filter`、`test/quota-window`。
- 已有未完成工作时，可以用 `git worktree add --no-track -b docs/clarify-setup ../mochi-docs origin/main` 新开工作目录，保留原目录的修改。
- 涉及新功能或行为变化，先查看[现行规格](openspec/specs/)和[活动变更](openspec/changes/)，在 PR 里说明关联需求和验收场景。小修复写清复现方法和回归用例即可。界面修改遵循 [DESIGN.md](DESIGN.md)。

## 验证改动

在仓库根目录运行。开发环境使用 Windows x64、Rust stable MSVC、C++ 生成工具和 Windows SDK，详见[本地构建与测试](docs/build.md)。无需提供真实账号、私钥或完整精灵包。

| 改动 | 建议在本机验证 |
| --- | --- |
| 文档、链接、规格 | 暂存后运行下面的链接检查。修改 OpenSpec 时再做严格校验。 |
| Rust 代码 | 先复现问题，再运行下面的快速检查。涉及子进程、运行时加载、写入和恢复时追加相关用例，用临时目录与虚构账号验证。 |
| 界面、任务栏、精灵 | 附改动前后的脱敏截图或短录屏，说明系统、缩放和实测范围。精灵只在提醒时短暂出现。 |
| 服务接入 | 附脱敏样例、单位与周期，覆盖无数据、过期、限流等情况。把离线结果与真实对账分开。 |
| 安装、更新和打包 | 参照[打包说明](packaging/README.md)验证未签名候选包、升级与回退。 |

```powershell
python -B scripts/check.py
```

从仓库根目录运行，使用 Python 3.11+。需要先看范围时加 `--plan`，补测可加 `--extra cli:cli:version_matches_package`。脚本会合并本地变更和分支差异。详见[测试范围、限流和报告](docs/testing.md)。普通提交无需在本地重复 CI 全量。

## 提交与开 PR

只暂存这次需要的文件。下面以更新中文上手指南为例。链接检查需要 Python 3，`--staged` 读取 Git 暂存内容。

```powershell
git status --short
git diff
git add -- docs/getting-started.zh-CN.md
git diff --cached --check
git diff --cached
python -B scripts/check-doc-links.py --staged
# 改动 OpenSpec 时使用与 CI 一致的版本
npx --yes @fission-ai/openspec@2.4.1 validate --all --strict
git commit -m "docs: clarify portable setup on Windows"
git status --short --branch
git log -1 --oneline
git push -u origin docs/clarify-setup
```

提交消息用 `类型: 摘要`，常用类型为 `fix`、`feat`、`docs`、`test` 和 `chore`。提交前逐项检查差异，排除无关格式化、`target/`、安装包、密钥、会话、真实账号数据、个人路径和未获授权的素材。日志和截图也要脱敏。

在 GitHub 选择 `chukui2005/AgentMochi:main` 作为目标，按[模板](.github/PULL_REQUEST_TEMPLATE.md)说明动机、改动、验证和未测项。需要修订时继续推到同一分支。发生冲突时在贡献分支合入最新主分支，解决冲突后重跑相关检查。

## 合并与发布

1. 维护者审查最新差异，确认问题已解决、测试覆盖关键路径、审查意见已处理。提交更新后重新核对。
2. 在 PR 的 Checks 中查看最新提交的 [Windows 工作流](.github/workflows/windows.yml)。`check` 在同一轮收集 Rust 和 Python 覆盖率，并验证格式、Clippy、文档和规格。`package` 在独立的 Windows 环境构建并校验未签名候选包。缺少检查时先排查触发原因。
3. GitHub 要求经过 PR，当前要求的批准数为 0。[必需检查规则](https://github.com/chukui2005/AgentMochi/rules/30880490)要求 GitHub Actions 的 `check` 和 `package` 通过。维护者仍需审查并选择合并。
4. 用户可见的变化记录在[变更日志](CHANGELOG.md)的未发布部分。普通 PR 保持版本号不变，不打标签、不签署更新清单、不创建 Release。发布另行确认，见[分发流程](packaging/README.md)。

已明确安排发布的 PR 可同时准备版本号、变更日志和发行说明。合入后等待 main 的 Windows 两项检查完成。维护者在本机签署该次构建，确认发布后只推送对应的附注标签。[发布工作流](.github/workflows/publish-release.yml)会自动创建草稿、核对附件并公开。请勿对正式版使用轻量标签或批量推送标签。

自动化代理遵循相同的分支规则。开始前核对仓库、分支与已有修改，交付时说明提交、测试和局限。未经授权不推送或合并，协作分工见[开发约定](AGENTS.md)。

## English quick start

Fork the repository or create a topic branch from the latest `main`. Open a PR against `chukui2005/AgentMochi:main` for every change. Direct pushes, force pushes and deletion of `main` are blocked. The ruleset does not require an approval count. Maintainers review the diff and wait for both `check` and `package` on the latest revision before merging.

Run `python -B scripts/check.py` from the repository root. Use `--plan` to inspect scope or repeat `--extra` for more cases. CI runs the full suite with coverage once per PR revision. Both Windows checks are required. See the [Windows build guide](docs/build.md) and [test guide](docs/testing.md). Include a reproducer, tests and any gaps. Use synthetic account data and redact screenshots. Never attach credentials or raw session files. Keep version bumps, signing and releases separate from ordinary PRs.
