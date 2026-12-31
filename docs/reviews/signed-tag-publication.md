# Windows 正式版交付验证

## 重复运行的基线

v0.1.4 的三个 Windows 运行，按提交、包、目标、特性、完整用例名和结果逐项比较，三次均为 Rust 743 通过、23 忽略，Python 40 通过。Rust 行覆盖均为 39,280 / 50,371，Python 为 1,159 / 2,407。秒数为 GitHub 作业起止时间，两个作业并行。

| 时点 | check | package |
| --- | ---: | ---: |
| [发布 PR](https://github.com/chukui2005/AgentMochi/actions/runs/52886555199) | 531 s | 278 s |
| [合入 main](https://github.com/chukui2005/AgentMochi/actions/runs/52887794304) | 500 s | 400 s |
| [推送版本标签](https://github.com/chukui2005/AgentMochi/actions/runs/52889007531) | 235 s | 417 s |

保留前两轮完整验证。新[发布工作流](../../.github/workflows/publish-release.yml)在标签阶段不再调用 Rust 编译、全量测试和 NSIS。原标签轮耗时较长的作业是 417 秒。新流程仍需下载、复核和上传附件，不能把 417 秒直接计为实测节省。中英文入口跟随 Latest，更新版本号无需再单独改首页。

## 本机验证

- 在 Windows 11 使用 `python -B scripts/python_tests.py packaging <输出路径>` 导出完整用例名。原有 20 项全部保留，新增 9 项，忽略仍为零。两次同类运行分别约 1.1 秒和 2.2 秒，含启动开销。
- 用同一个已构建的 x64 客户端执行 `packaging/Test-Candidate.ps1`，提取公共校验和写入逻辑前后分别为 10.4 秒和 11.6 秒。候选四项全部通过，两个目录的文件摘要一致。分别用 actionlint 和 OpenSpec 严格校验工作流及规格。
- 使用临时 Ed25519 密钥和模拟 GitHub 完成双通道签名、只读验证、草稿核验与公开后 Latest 复查。模拟过期、不同提交、部分重跑、标签变动、签名或摘要损坏、已有草稿、缺少附件、网络读写失败。用分支事件调用发布入口返回退出码 1，在远端请求前停止。
- 使用真实 GitHub CLI 只读查询既有 Windows 运行，拒绝没有候选的旧运行，另行下载旧运行的测试报告并核对 GitHub 摘要。工作流修改按影响分析由 PR CI 跑一次全量及覆盖率，实际清单和耗时随 PR 保存。

## 首次发布时仍需确认

本次不使用生产密钥、不推送标签、不创建真实草稿。下次获准发布后按[操作说明](../../packaging/README.md)核对标签工作流、附件、Latest、备用入口和客户端更新，并记录真实标签到公开耗时。
