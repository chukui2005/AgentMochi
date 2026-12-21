//! `add-key` 与 `providers` 的静态支持范围。

use agentmochi_core::model::Provider;

/// 通过本机 DPAPI 保存 API Key 的四家服务。
pub fn is_key_service(provider: Provider) -> bool {
    matches!(
        provider,
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter | Provider::Glm
    )
}

pub const KEY_SERVICE_LIST: &str = "DeepSeek、Kimi、OpenRouter、智谱 GLM";

/// 九家服务与支持范围，与本地配置无关。
pub fn providers_text() -> String {
    [
        ("claude_code", "Claude Code", "refresh：只重读本地样本；status：实时重读；add-key：不支持"),
        ("codex", "Codex", "refresh：需 --codex-exe 且交互确认，不落盘；status：不缓存，显示 waiting；add-key：不支持"),
        ("cursor", "Cursor", "暂不支持个人剩余：官方仅提供团队 Admin API（团队用量/支出），不作为个人配额；无官方公开个人来源"),
        ("github_copilot", "GitHub Copilot", "refresh：需 --copilot-runtime <绝对 copilot-runtime.exe 路径> 且交互确认，官方 SDK account.getQuota；status：读取最新快照；add-key：不支持（使用本机 Copilot 登录）"),
        ("deepseek", "DeepSeek", "refresh：账户余额；status：读取最新快照；add-key：支持"),
        ("kimi", "Kimi 开放平台", "refresh：账户余额；status：读取最新快照；add-key：支持"),
        ("glm", "智谱 GLM Coding Plan", "refresh：Coding Plan 额度（Authorization 原始 Key）；status：读取最新快照；add-key：支持"),
        ("siliconflow", "SiliconFlow 中国站", "不可用：旧 /v1/user/info 已于 2026-08-14 停服，暂无可确认公开替代接口；不轮询旧路径"),
        ("openrouter", "OpenRouter", "refresh：默认 Key 限额；status：读取最新快照；add-key：支持"),
    ]
    .into_iter()
    .fold(
        String::from("AgentMochi 支持范围（九家，与本地配置无关）\n"),
        |mut text, (id, name, support)| {
            text.push_str(&format!("{id:<16}{name:<22}{support}\n"));
            text
        },
    )
}
