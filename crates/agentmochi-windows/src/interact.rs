//! 用量环按选中账号标识读取悬停内容，明细窗口按身份筛选。

use crate::{Action, Detail, Panel};
use agentmochi_core::{
    model::Provider,
    settings::{AlertPosition, Language, localized},
    summary::provider_mark,
};

/// 明细窗当前显示的账号集合；只存身份，不存行号，面板更新后重新筛选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    /// 总览：全部账号，也是仪表盘入口。
    All,
    /// 同一服务的全部账号。
    Provider(Provider),
    /// 单个账号。
    Account(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SpriteSource {
    Service(Provider),
    Downloaded(agentmochi_core::sprites::Pack),
    Gemini,
    Doubao,
    Qwen,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpriteCue {
    pub source: SpriteSource,
    pub kind: agentmochi_core::alerts::EventKind,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Preview {
    pub position: AlertPosition,
    pub language: Language,
    /// No skin means a text-only sample with no account attached.
    pub skin: Option<SpriteCue>,
}

/// 覆盖窗和明细窗推给托盘运行时的请求；由托盘消息循环处理，不在窗口过程里借用服务。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Action(Action),
    Open(View),
    /// Account from the last successfully presented taskbar frame.
    Dashboard(u64),
    /// 打开总览并提示选择账号刷新。
    OpenForRefresh,
    /// 打开原生设置窗口。
    OpenSettings,
    OpenAccounts,
    OpenRelay(u64),
    OpenConnection(u64),
    Preview(Preview),
    /// 设置窗口提交的完整表单，由托盘处理后交给后台写回。
    SaveSettings(Box<agentmochi_core::settings::SettingsForm>),
    /// 进入或离开用量环。
    Relayout,
}

/// 视图筛选出的账号行。
pub fn view_rows(panel: &Panel, view: &View) -> Vec<usize> {
    match view {
        View::All => (0..panel.rows.len()).collect(),
        View::Provider(provider) => panel
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.account.provider == *provider)
            .map(|(index, _)| index)
            .collect(),
        View::Account(id) => panel
            .rows
            .iter()
            .position(|row| row.account.id == *id)
            .into_iter()
            .collect(),
    }
}

/// 只有服务给出确认文案时才允许刷新，并把面板里的原始账号对象原样派发。
pub fn refresh_action(row: &Detail) -> Option<Action> {
    row.confirmation
        .as_ref()
        .map(|_| Action::Refresh(row.account.clone()))
}

/// 超过上限的文本截断并加省略号；按字符计数，不切断多字节字符。
pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 别名在列表、悬停与菜单里最多显示的字符数。
pub const ALIAS_MAX_CHARS: usize = 12;

/// 账号行标题：服务短标记、别名、账号 ID 与状态标记。
pub fn row_title_for(row: &Detail, language: Language) -> String {
    let mut title = format!(
        "{} {} · ID {}",
        provider_mark(row.account.provider),
        truncate(row.public_alias(), ALIAS_MAX_CHARS),
        row.account.id
    );
    if row.urgent {
        title.push_str(&localized(language, " · 告急", " · urgent"));
    }
    if !row.account.enabled {
        title.push_str(&localized(language, " · 已停用", " · disabled"));
    }
    title
}

/// The exact same short rows feed the native Shell fallback and the card.
/// The original detail text may include diagnostics and must stay off hover.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TipLine {
    pub heading: bool,
    pub label: String,
    pub value: String,
    pub note: String,
}

impl TipLine {
    fn heading(label: impl Into<String>) -> Self {
        Self {
            heading: true,
            label: label.into(),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn plain(&self) -> String {
        [self.label.as_str(), &self.value, &self.note]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ")
    }
}

fn account_name(panel: &Panel, row: &Detail) -> String {
    let provider = row.account.provider;
    let service = crate::settings_window::service_name(provider);
    if panel.rows.iter().any(|other| {
        other.account.provider == provider
            && other.account.enabled
            && other.account.id != row.account.id
    }) {
        format!(
            "{service} · {}",
            truncate(row.public_alias(), ALIAS_MAX_CHARS)
        )
    } else {
        service.into()
    }
}

#[cfg(test)]
pub(crate) fn ring_tip(panel: &Panel) -> Vec<TipLine> {
    ring_tip_at(panel, 0)
}

pub(crate) fn product_tip() -> Vec<TipLine> {
    vec![TipLine::heading(crate::tray::TOOLTIP)]
}

pub(crate) fn ring_tip_at(panel: &Panel, index: usize) -> Vec<TipLine> {
    // A stale selection must never reveal a different account of the same service.
    let row = panel.summary.cells.get(index).and_then(|cell| {
        panel.rows.iter().find(|row| {
            row.account.enabled
                && Some(row.account.id) == panel.account_at(index)
                && provider_mark(row.account.provider) == cell.mark
        })
    });
    let Some(row) = row else {
        return product_tip();
    };
    let hover = &row.hover;
    let mut title = TipLine::heading(account_name(panel, row));
    title.note = hover.status.clone();
    if let [one] = hover.readings.as_slice()
        && one.reset.is_empty()
        && title.note.is_empty()
    {
        title.value = format!("{}  {}", one.label, one.value);
        return vec![title];
    }
    let mut lines = vec![title];
    lines.extend(hover.readings.iter().take(2).map(|r| TipLine {
        label: r.label.clone(),
        value: r.value.clone(),
        note: r.reset.clone(),
        ..TipLine::default()
    }));
    lines
}

/// 明细窗视图标题。
pub fn view_title(panel: &Panel, view: &View) -> String {
    view_title_for(panel, view, panel.language)
}

pub fn view_title_for(panel: &Panel, view: &View, language: Language) -> String {
    match view {
        View::All => localized(language, "总览 · 全部账号", "Overview · all accounts"),
        View::Provider(provider) => localized(
            language,
            &format!("{} 账号", provider_mark(*provider)),
            &format!("{} accounts", provider_mark(*provider)),
        ),
        View::Account(id) => panel
            .rows
            .iter()
            .find(|row| row.account.id == *id)
            .map(|row| row_title_for(row, language))
            .unwrap_or_else(|| localized(language, "账号明细", "Account details")),
    }
}

/// 明细窗正文：提示、账号别名与 ID、固定标签行。
pub fn details_text(panel: &Panel, rows: &[usize], notice: &str) -> String {
    details_text_for(panel, rows, notice, panel.language)
}

pub fn details_text_for(panel: &Panel, rows: &[usize], notice: &str, language: Language) -> String {
    let mut text = String::new();
    if !notice.is_empty() {
        text.push_str(&localized(language, "提示：", "Notice: "));
        text.push_str(notice);
        text.push_str("\r\n\r\n");
    }
    if rows.is_empty() {
        text.push_str(&localized(
            language,
            "没有可显示的账号。",
            "No account to show.",
        ));
        return text;
    }
    for (position, index) in rows.iter().enumerate() {
        let Some(row) = panel.rows.get(*index) else {
            continue;
        };
        if position > 0 {
            text.push_str("\r\n");
        }
        for line in std::iter::once(row_title_for(row, language)).chain(row.lines.iter().cloned()) {
            text.push_str(&line);
            text.push_str("\r\n");
        }
    }
    text
}

/// 明细窗正文只显示选中的那一个账号，列表仍保留全部候选。
#[cfg(test)]
pub fn body_rows(rows: &[usize], selected: Option<usize>) -> Vec<usize> {
    selected
        .and_then(|position| rows.get(position).copied())
        .into_iter()
        .collect()
}

/// 明细窗账号列表的条目文本。
pub fn list_labels(panel: &Panel, rows: &[usize]) -> Vec<String> {
    list_labels_for(panel, rows, panel.language)
}

pub fn list_labels_for(panel: &Panel, rows: &[usize], language: Language) -> Vec<String> {
    rows.iter()
        .filter_map(|index| panel.rows.get(*index))
        .map(|row| row_title_for(row, language))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::{
        model::Account,
        summary::{Cell, Summary},
    };

    fn detail(id: u64, provider: Provider, alias: &str, urgent: bool, confirm: bool) -> Detail {
        Detail {
            private: false,
            account: Account {
                id,
                provider,
                alias: alias.to_owned(),
                enabled: true,
            },
            urgent,
            hover: Default::default(),
            lines: vec!["窗口 45% · 重置 2 小时".to_owned()],
            confirmation: confirm.then(|| format!("将刷新 {alias}，是否继续？")),
        }
    }

    fn panel() -> Panel {
        let rows = vec![
            detail(1, Provider::Deepseek, "个人", false, true),
            detail(2, Provider::Deepseek, "工作", true, true),
            detail(3, Provider::Kimi, "测试", true, false),
            detail(4, Provider::Openrouter, "备用", false, true),
        ];
        Panel {
            sprite_links: Default::default(),
            indicators: vec![Default::default()],
            summary: Summary::default(),
            preferences: Default::default(),
            rows,
            notice: "已刷新 2 个账号".to_owned(),
            language: agentmochi_core::settings::Language::ZhCn,
        }
    }

    fn mk_summary(cells: &[(&str, &str)], folded: usize) -> Summary {
        Summary {
            cells: cells
                .iter()
                .map(|(mark, text)| Cell {
                    mark: (*mark).to_owned(),
                    text: (*text).to_owned(),
                    percent: None,
                    tone: agentmochi_core::summary::Tone::Green,
                })
                .collect(),
            folded,
            visible: true,
        }
    }

    #[test]
    fn ring_identity_and_tooltip_follow_the_selected_account() {
        use agentmochi_core::summary::Tone;
        let mut p = panel();
        p.preferences.mode = agentmochi_core::summary::SummaryMode::Ball;
        let mut summary = mk_summary(&[("DS", "")], 0);
        for n in [0, 1, 25, 50, 99, 100] {
            let cell = &mut summary.cells[0];
            cell.percent = Some(n);
            cell.text = format!("{n}%");
            cell.tone = if n < 5 { Tone::Red } else { Tone::Green };
            let pixels = crate::icon::ring(Some(cell), 36, true);
            for id in [1, 2] {
                p.indicators[0].account_id = id;
                p.summary = summary.clone();
                assert_eq!(
                    ring_tip(&p)[0].label,
                    format!("DeepSeek · {}", p.rows[id as usize - 1].account.alias)
                );
                assert_eq!(pixels, crate::icon::ring(summary.cells.first(), 36, true));
            }
        }
        let mut fallback = summary.cells[0].clone();
        fallback.mark = "AB".into();
        let ab = crate::icon::ring(Some(&fallback), 36, true);
        fallback.mark = "CD".into();
        assert_ne!(ab, crate::icon::ring(Some(&fallback), 36, true));
    }

    #[test]
    fn refresh_requires_confirmation_and_keeps_original_account() {
        let mut p = panel();
        let row = &mut p.rows[3];
        assert_eq!(
            refresh_action(row),
            Some(Action::Refresh(row.account.clone()))
        );
        row.confirmation = None;
        assert_eq!(refresh_action(row), None);
    }

    #[test]
    fn view_rows_filter_all_provider_and_account() {
        let panel = panel();
        assert_eq!(view_rows(&panel, &View::All), vec![0, 1, 2, 3]);
        assert_eq!(
            view_rows(&panel, &View::Provider(Provider::Deepseek)),
            vec![0, 1]
        );
        assert_eq!(view_rows(&panel, &View::Account(3)), vec![2]);
        // 账号被删除后视图为空，不显示别的账号。
        assert!(view_rows(&panel, &View::Account(99)).is_empty());
    }

    #[test]
    fn moving_between_providers_never_reuses_the_previous_tip() {
        let mut p = panel();
        p.indicators[0].account_id = 2;
        p.indicators.push(crate::Indicator {
            account_id: 3,
            ..Default::default()
        });
        p.summary = mk_summary(&[("DS", "¥23"), ("KM", "¥12")], 0);
        p.rows[2].hover = crate::HoverSummary {
            readings: vec![crate::HoverReading {
                label: "余额".into(),
                value: "¥12".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
        .into();
        assert_eq!(ring_tip_at(&p, 0)[0].label, "DeepSeek · 工作");
        assert_eq!(ring_tip_at(&p, 1)[0].plain(), "Kimi  余额  ¥12");
        p.rows.swap(1, 2);
        assert_eq!(ring_tip_at(&p, 1)[0].plain(), "Kimi  余额  ¥12");
        p.rows[1].account.enabled = false;
        assert_eq!(ring_tip_at(&p, 1)[0].plain(), "AgentMochi");
    }

    #[test]
    fn hover_omits_ids_diagnostics_and_other_accounts() {
        let mut p = panel();
        p.preferences.mode = agentmochi_core::summary::SummaryMode::Ball;
        p.indicators[0].account_id = 2;
        assert_eq!(ring_tip(&p), vec![TipLine::heading("AgentMochi")]);
        p.summary = mk_summary(&[("DS", "¥23")], 0);
        p.rows[1].lines = vec!["状态正常".into(), "上次采样 · 仅详情可见".into()];
        p.rows[1].hover = crate::HoverSummary {
            readings: vec![crate::HoverReading {
                label: "余额".into(),
                value: "¥23.456".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
        .into();
        let brief = ring_tip(&p);
        assert_eq!(brief.len(), 1);
        assert_eq!(brief[0].plain(), "DeepSeek · 工作  余额  ¥23.456");
        p.rows[0].account.enabled = false;
        assert_eq!(ring_tip(&p)[0].label, "DeepSeek");
        p.indicators[0].account_id = 9;
        assert_eq!(ring_tip(&p)[0].plain(), "AgentMochi");
    }

    #[test]
    fn dual_quota_keeps_windows_values_resets_and_warning_together() {
        let mut p = panel();
        p.rows[2].account.provider = Provider::Codex;
        p.rows[2].hover = crate::HoverSummary {
            status: "预警".into(),
            primary: 0,
            readings: vec![
                crate::HoverReading {
                    label: "5 小时".into(),
                    value: "剩余 12%".into(),
                    reset: "1 小时后重置".into(),
                },
                crate::HoverReading {
                    label: "7 天".into(),
                    value: "剩余 60%".into(),
                    reset: "2 天后重置".into(),
                },
            ],
        }
        .into();
        p.indicators[0].account_id = p.rows[2].account.id;
        p.summary = mk_summary(&[(provider_mark(Provider::Codex), "")], 0);
        let lines = ring_tip(&p);
        assert_eq!(
            lines.iter().map(TipLine::plain).collect::<Vec<_>>(),
            [
                "Codex  预警",
                "5 小时  剩余 12%  1 小时后重置",
                "7 天  剩余 60%  2 天后重置"
            ]
        );
        assert!(lines[0].heading && !lines[1].heading && !lines[2].heading);
        let weekly = std::sync::Arc::make_mut(&mut p.rows[2].hover);
        weekly.primary = 1;
        weekly.readings[0].value = "剩余 80%".into();
        weekly.readings[1].value = "剩余 10%".into();
        assert_eq!(ring_tip(&p)[2].value, "剩余 10%");
        p.indicators[0].account_id = p.rows[1].account.id;
        assert_eq!(ring_tip(&p), vec![TipLine::heading("AgentMochi")]);
    }

    #[test]
    fn body_rows_only_keeps_selected_account_of_current_view() {
        let panel = panel();
        let rows = view_rows(&panel, &View::All);
        assert_eq!(rows, vec![0, 1, 2, 3]);
        // 选中 KM（下标 2）时正文只有 KM，列表仍是全部候选。
        assert_eq!(body_rows(&rows, Some(2)), vec![2]);
        let text = details_text(&panel, &body_rows(&rows, Some(2)), "");
        assert!(text.contains("KM 测试 · ID 3"));
        assert!(!text.contains("DS 个人"));
        // 没有选中项时正文为空提示，不把整份列表塞进正文。
        assert!(body_rows(&rows, None).is_empty());
        assert_eq!(
            details_text(&panel, &body_rows(&rows, None), ""),
            "没有可显示的账号。"
        );
        assert!(body_rows(&rows, Some(9)).is_empty());
    }

    #[test]
    fn details_text_shows_alias_id_lines_and_notice() {
        let panel = panel();
        let rows = view_rows(&panel, &View::All);
        let text = details_text(&panel, &rows, &panel.notice);
        assert!(text.starts_with("提示：已刷新 2 个账号\r\n\r\n"));
        assert!(text.contains("DS 个人 · ID 1"));
        assert!(text.contains("窗口 45% · 重置 2 小时"));
        assert!(text.contains("DS 工作 · ID 2 · 告急"));
        assert!(text.contains("OR 备用 · ID 4"));
        // 每个账号之间空一行，正文多行可滚动。
        assert!(text.contains("\r\n\r\nDS 工作"));
        assert_eq!(details_text(&panel, &[], ""), "没有可显示的账号。");
        assert_eq!(list_labels(&panel, &rows).len(), 4);
        assert_eq!(list_labels(&panel, &rows)[2], "KM 测试 · ID 3 · 告急");
    }

    #[test]
    fn titles_use_fixed_labels_and_service_marks() {
        let panel = panel();
        assert_eq!(view_title(&panel, &View::All), "总览 · 全部账号");
        assert_eq!(
            view_title(&panel, &View::Provider(Provider::Kimi)),
            "KM 账号"
        );
        assert_eq!(view_title(&panel, &View::Account(4)), "OR 备用 · ID 4");
        assert_eq!(view_title(&panel, &View::Account(99)), "账号明细");
    }
}
