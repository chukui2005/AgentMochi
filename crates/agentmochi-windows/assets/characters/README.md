# 临时 AI 娘角色占位素材

本目录是 v0.0.12（任务 5.5）用于验证**角色加载、按服务绑定、状态动画、透明窗口、损坏回退和提醒机制**的临时原创占位素材，**不是最终角色美术**。最终角色原画和动画素材由后续设计阶段统一完成。

- 生成方式：`generate_placeholders.py` 使用程序化矢量图形生成，未复制或打包任何参考图、同人二创图、厂商 logo 或官方素材。
- 素材来源与授权：本目录全部 `.mchi` 和 `placeholder-contact-sheet.png` 均为 AgentMochi 项目本次开发的原创临时素材，随项目按 Apache-2.0 许可分发（见仓库根目录 `LICENSE`）。
- 角色区分：每个服务使用独立的颜色、发型轮廓、服装与道具占位设计（Claude 橙发花饰书本；Codex 银发终端纹样，ChatGPT 娘对应关系待定稿；Cursor 青绿短发光标；GitHub Copilot 绿白短发护目镜；DeepSeek 蓝发鲸尾女仆装；Kimi 银发月牙音符；GLM 紫发星饰卷轴；SiliconFlow 青蓝双尾波浪；OpenRouter 平台多色路线箭头，不指向特定模型）。仅用于功能验证，不代表最终人设辨识度或美术质量。
- 状态：`idle`、`sleepy`（困倦）、`wilted`（萎靡）、`panic`（预测慌张）、`error`（错误）、`recovered`（恢复）。每个状态 6 帧，每帧 333 ms，总长约 2 秒，符合默认 1–3 秒播放窗口。
- 文件格式：`MCHI` 头（4 字节魔数、u16 版本=1、宽、高、帧间隔毫秒、帧数、保留）+ 逐帧 64×64 预乘 Alpha BGRA 原始像素。`idle` 与 `recovered` 等状态帧均由生成脚本可重现。
- 后续替换：窗口渲染层通过服务（`Provider`）选择 `assets/characters/<provider_segment>/<state>.mchi`，状态机与额度绑定独立于美术资源；后续可保持同一加载接口替换为高质量素材。完整外部皮肤包和换肤体验留待任务 5.6。
