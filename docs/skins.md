# 本地预警皮肤

从托盘打开「设置」，进入「精灵」页，点击「精灵皮肤」，选择服务，再选择「导入 skin.json」或「恢复默认皮肤」。换肤单独生效，无须再点保存。下一次符合条件的预警使用新皮肤。安装本身不触发动画，不修改账号、阈值或提醒开关。

也可在终端运行以下命令。服务标识可用 `agentmochi providers` 查看。

```powershell
agentmochi skin apply deepseek "D:\Art\DeepSeek\skin.json"
agentmochi skin reset deepseek
```

## 制作一个包

复制[示例清单](../examples/skins/deepseek/skin.json)，把三张同名精灵图放在同一目录。仓库只提供清单，画师可替换文件名和署名。示例对应本机试映的 5 列 × 6 行透明 PNG，每格 229 × 229。文件名只用英文字母、数字、短横线和下划线，扩展名小写。清单用 UTF-8 编码，最多 32 KiB，每个素材文件最多 12 MiB。只选择可信的本地文件。

```json
{
  "version": 1,
  "name": "我的提醒",
  "author": "作者署名",
  "warning":   {"kind": "sheet", "file": "sleepy.png"},
  "depleted":  {"kind": "apng",  "file": "wilted.png"},
  "predicted": {"kind": "webp",  "file": "panic.webp"}
}
```

| kind | 文件与尺寸 |
| --- | --- |
| sequence | 用 `files` 替换 `file`，按播放顺序列出 30 个 240 × 240 静态 PNG 文件名 |
| sheet | 一张静态 PNG，恰好 30 个等大正方形格，无边距和格间距，每格边长至多 240 像素，逐行从左到右读取，居中补透明边 |
| apng | 扩展名为 `.png` 的 APNG，画布 240 × 240，30 帧 |
| webp | 动态 `.webp`，画布 240 × 240，30 帧 |

`warning` 表示警告时打哈欠，`depleted` 表示紧急时萎靡，`predicted` 表示预测耗尽时慌张。三段各 30 帧，运行时统一分布在 5 秒内，包含淡入淡出，忽略源文件的循环和时长。请将角色脚底对齐并留出透明边缘。窗口在主屏工作区右下角播放一次，结束后隐藏。

## 存储和回退

独立进程解码并校验三个状态后，以临时文件整体替换 `%APPDATA%\AgentMochi\skins\<服务>.pack`。每个服务约占 19.8 MiB。安装失败保留原包。缓存按状态做 CRC32 完整性检查，状态损坏时尝试同服务的默认素材。恢复默认会删除该服务的编译缓存，源图片不受影响。配置导出不包含本地包或素材路径。

默认素材取自程序旁的 `alert-art`。DeepSeek、Claude Code、Kimi 和 Codex 分别对应自己的文件前缀。Cursor 用 `grok` 前缀。具体映射见[角色选用原则](ai-characters.md)。没有绑定或缺少可用素材时，保留已启用的文字提醒渠道。仅为本机导入的素材请自行留存来源与许可记录。
