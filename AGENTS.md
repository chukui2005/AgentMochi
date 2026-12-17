# 开发约定

从本仓库根目录运行 OpenSpec，依据 openspec/changes 中的当前任务逐项实现和验证。同步更新 CHANGELOG 和对应文档。构建步骤见 [docs/build.md](docs/build.md)。

保持 core 与界面解耦。测试使用临时目录和虚构数据。禁止在配置、日志、错误文本和测试产物中写入真实密钥或会话内容。
