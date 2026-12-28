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
        ("codex", "Codex", "自动监控：设置 → 连接与授权（codex.exe）；未绑定时 refresh：--codex-exe，确认后只查本次，不保存额度；status：读取监控快照，无快照时显示 waiting；add-key：不支持"),
        ("cursor", "Cursor", "暂不支持个人剩余：官方仅提供团队 Admin API（团队用量/支出），不作为个人配额；无官方公开个人来源"),
        ("github_copilot", "GitHub Copilot", "自动监控：设置 → 连接与授权（copilot-runtime.exe）；未绑定时 refresh：--copilot-runtime，确认后通过官方 SDK account.getQuota 查询；status：读取最新快照；add-key：不支持（使用本机 Copilot 登录）"),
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

#[cfg(test)]
mod tests {
    #[test]
    fn runtime_providers_distinguish_manual_and_automatic_readings() {
        let text = super::providers_text();
        for (id, flag) in [
            ("codex ", "--codex-exe"),
            ("github_copilot ", "--copilot-runtime"),
        ] {
            let row = text.lines().find(|line| line.starts_with(id)).unwrap();
            for hint in ["自动监控", "连接与授权", "未绑定", flag, "快照"] {
                assert!(row.contains(hint), "{row}");
            }
        }
        assert!(!text.contains("status：不缓存"));
    }
}
