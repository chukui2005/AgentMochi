//! 4.3 面板交互的纯逻辑：格到账号的映射、悬停提示、明细文本与视图筛选。
//!
//! 只读内存快照，不调用 Win32；覆盖窗、明细窗与离线测试共用同一份计算。
//! 摘要格与服务账号通过 `provider_mark` 对应，面板更新后不会把操作落到别的账号上。

use crate::{Action, Detail, Panel};
use agentmochi_core::{
    model::Provider,
    settings::{Language, localized},
    summary::{GUIDE_MARK, QUIET_DOT_MARK, Summary, URGENT_MARK, provider_mark},
};

/// 左键或右键指向的摘要元素。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// 服务格或合并告急格，按摘要格短标记识别。
    Cell(String),
    /// `+N` 折叠入口。
    Folded,
    /// 卡片之间的空隙或没有布局。
    None,
}

/// 明细窗当前显示的账号集合；只存身份，不存行号，面板更新后重新筛选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    /// 总览：全部账号，也是仪表盘入口。
    All,
    /// 合并告急格：所有告急账号。
    Urgent,
    /// 同一服务的全部账号。
    Provider(Provider),
    /// 折叠在 `+N` 后的服务。
    Folded,
    /// 单个账号。
    Account(u64),
}

/// 刷新入口在菜单打开时确定的计划，确认后才派发，避免面板更新后刷错账号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshPlan {
    /// 没有可刷新的账号，或服务未给出确认文案。
    None,
    /// 只有一个账号：确认文案后刷新该账号。
    Single(Box<Detail>),
    /// 多个账号：打开明细窗由用户明确选择。
    Group(View, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SpriteSource {
    Service(Provider),
    Downloaded(agentmochi_core::sprites::Pack),
    Gemini,
    Doubao,
    Qwen,
}

/// 覆盖窗和明细窗推给托盘运行时的请求；由托盘消息循环处理，不在窗口过程里借用服务。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Action(Action),
    Open(View),
    /// 打开总览并提示选择账号刷新。
    OpenForRefresh,
    /// 打开原生设置窗口。
    OpenSettings,
    OpenAccounts,
    OpenRelay(u64),
    OpenConnection(u64),
    Preview(
        SpriteSource,
        agentmochi_core::alerts::EventKind,
        String,
        Language,
    ),
    /// 设置窗口提交的完整表单，由托盘处理后交给后台写回。
    SaveSettings(Box<agentmochi_core::settings::SettingsForm>),
    /// 悬停结束后重新定位摘要窗。
    Relayout,
    Exit,
}

/// 摘要格标记是否代表该账号：合并告急格按告急标记，其余按服务短标记。
pub fn row_matches_mark(row: &Detail, mark: &str) -> bool {
    if mark == URGENT_MARK {
        row.urgent
    } else {
        provider_mark(row.account.provider) == mark
    }
}

/// 摘要格对应的账号行下标。
pub fn cell_rows(panel: &Panel, mark: &str) -> Vec<usize> {
    if mark == GUIDE_MARK || mark == QUIET_DOT_MARK {
        return (0..panel.rows.len()).collect();
    }
    panel
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row_matches_mark(row, mark))
        .map(|(index, _)| index)
        .collect()
}

/// 已经露出在摘要格里的服务：合并告急格只算其中告急账号所属的服务。
pub fn shown_providers(panel: &Panel, summary: &Summary) -> Vec<Provider> {
    let mut providers: Vec<Provider> = Vec::new();
    for cell in &summary.cells {
        if cell.mark == GUIDE_MARK || cell.mark == QUIET_DOT_MARK {
            continue;
        }
        let mut add = |provider: Provider| {
            if !providers.contains(&provider) {
                providers.push(provider);
            }
        };
        if cell.mark == URGENT_MARK {
            for row in panel.rows.iter().filter(|row| row.urgent) {
                add(row.account.provider);
            }
        } else if let Some(row) = panel
            .rows
            .iter()
            .find(|row| provider_mark(row.account.provider) == cell.mark)
        {
            add(row.account.provider);
        }
    }
    providers
}

/// 折叠在 `+N` 后的账号行：所属服务没有露出在任何摘要格里。
///
/// `+N` 按服务计数；同属已展示服务的正常账号不算折叠，告急明细仍只列告急账号。
pub fn folded_rows(panel: &Panel, summary: &Summary) -> Vec<usize> {
    let shown = shown_providers(panel, summary);
    panel
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| !shown.contains(&row.account.provider))
        .map(|(index, _)| index)
        .collect()
}

/// 目标元素对应的账号行。
pub fn target_rows(panel: &Panel, summary: &Summary, target: &Target) -> Vec<usize> {
    match target {
        Target::Cell(mark) => cell_rows(panel, mark),
        Target::Folded => folded_rows(panel, summary),
        Target::None => Vec::new(),
    }
}

pub fn hover_rows(panel: &Panel, summary: &Summary, target: &Target) -> Vec<usize> {
    let mut rows = target_rows(panel, summary, target);
    if panel.preferences.mode == agentmochi_core::summary::SummaryMode::Ball {
        rows.retain(|&i| Some(panel.rows[i].account.id) == panel.ball_account);
    }
    rows
}

/// 视图筛选出的账号行。
pub fn view_rows(panel: &Panel, summary: &Summary, view: &View) -> Vec<usize> {
    match view {
        View::All => (0..panel.rows.len()).collect(),
        View::Urgent => panel
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.urgent)
            .map(|(index, _)| index)
            .collect(),
        View::Provider(provider) => panel
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.account.provider == *provider)
            .map(|(index, _)| index)
            .collect(),
        View::Folded => folded_rows(panel, summary),
        View::Account(id) => panel
            .rows
            .iter()
            .position(|row| row.account.id == *id)
            .into_iter()
            .collect(),
    }
}

/// 左键点击某个摘要元素后应打开的视图；没有账号时返回 `None`。
pub fn target_view(panel: &Panel, summary: &Summary, target: &Target) -> Option<View> {
    let rows = target_rows(panel, summary, target);
    match target {
        Target::None => None,
        Target::Folded => (!rows.is_empty()).then_some(View::Folded),
        Target::Cell(mark) if mark == GUIDE_MARK || mark == QUIET_DOT_MARK => Some(View::All),
        Target::Cell(mark) => match rows.as_slice() {
            [] => None,
            [single] => panel
                .rows
                .get(*single)
                .map(|row| View::Account(row.account.id)),
            _ if mark == URGENT_MARK => Some(View::Urgent),
            _ => panel
                .rows
                .get(rows[0])
                .map(|row| View::Provider(row.account.provider)),
        },
    }
}

/// 只有服务给出确认文案时才允许刷新，并把面板里的原始账号对象原样派发。
pub fn refresh_action(row: &Detail) -> Option<Action> {
    row.confirmation
        .as_ref()
        .map(|_| Action::Refresh(row.account.clone()))
}

/// 目标元素的刷新计划；单账号需确认文案，多账号先打开明细选择。
pub fn refresh_plan(panel: &Panel, summary: &Summary, target: &Target) -> RefreshPlan {
    let rows = target_rows(panel, summary, target);
    match rows.as_slice() {
        [] => RefreshPlan::None,
        [single] => match panel.rows.get(*single) {
            Some(row) if row.confirmation.is_some() => RefreshPlan::Single(Box::new(row.clone())),
            _ => RefreshPlan::None,
        },
        _ => match target_view(panel, summary, target) {
            Some(view) => RefreshPlan::Group(view, rows.len()),
            None => RefreshPlan::None,
        },
    }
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
#[cfg(test)]
pub fn row_title(row: &Detail) -> String {
    row_title_for(row, Language::ZhCn)
}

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

pub(crate) fn ring_tip(panel: &Panel) -> Vec<TipLine> {
    let rows = panel
        .summary
        .cells
        .first()
        .map(|cell| hover_rows(panel, &panel.summary, &Target::Cell(cell.mark.clone())))
        .unwrap_or_default();
    tooltip_lines(panel, &rows)
}

pub(crate) fn tooltip_lines(panel: &Panel, rows: &[usize]) -> Vec<TipLine> {
    let accounts: Vec<_> = rows
        .iter()
        .filter_map(|&i| panel.rows.get(i))
        .filter(|r| r.account.enabled)
        .collect();
    match accounts.as_slice() {
        [] => vec![TipLine::heading(crate::tray::TOOLTIP)],
        [row] => {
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
        _ => {
            // Merged cells, quiet mode and +N can cover a large account list.
            let mut lines = Vec::new();
            for row in accounts.iter().take(3) {
                let mut line = TipLine::heading(account_name(panel, row));
                if let Some(m) = row.hover.readings.get(row.hover.primary) {
                    line.value = format!("{}  {}", m.label, m.value);
                }
                line.note = row.hover.status.clone();
                lines.push(line);
            }
            let more = accounts.len() - lines.len();
            if more > 0 {
                lines.push(TipLine {
                    label: localized(
                        panel.language,
                        &format!("另有 {more} 个账号"),
                        &format!("+{more} more"),
                    ),
                    ..TipLine::default()
                });
            }
            lines
        }
    }
}

/// 明细窗视图标题。
pub fn view_title(panel: &Panel, view: &View) -> String {
    view_title_for(panel, view, panel.language)
}

pub fn view_title_for(panel: &Panel, view: &View, language: Language) -> String {
    match view {
        View::All => localized(language, "总览 · 全部账号", "Overview · all accounts"),
        View::Urgent => localized(language, "告急账号", "Urgent accounts"),
        View::Provider(provider) => localized(
            language,
            &format!("{} 账号", provider_mark(*provider)),
            &format!("{} accounts", provider_mark(*provider)),
        ),
        View::Folded => localized(language, "折叠的服务", "Folded services"),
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
        summary::{Cell, GUIDE_MARK, QUIET_DOT_MARK, Summary},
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
            ball_account: None,
            ring_style: Default::default(),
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
        let target = Target::Cell("DS".into());
        for n in [0, 1, 25, 50, 99, 100] {
            let cell = &mut summary.cells[0];
            cell.percent = Some(n);
            cell.text = format!("{n}%");
            cell.tone = if n < 5 { Tone::Red } else { Tone::Green };
            let pixels = crate::icon::ring(Some(cell), 36, true);
            for id in [1, 2] {
                p.ball_account = Some(id);
                let rows = hover_rows(&p, &summary, &target);
                assert_eq!(rows, vec![id as usize - 1]);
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
    fn cell_matches_rows_by_provider_mark_and_merged_cell_by_urgent() {
        let panel = panel();
        let summary = mk_summary(&[("!", "3 个告急"), ("DS", "45%")], 1);
        // 合并告急格列出全部告急账号，不按服务标记串号。
        assert_eq!(cell_rows(&panel, URGENT_MARK), vec![1, 2]);
        assert_eq!(cell_rows(&panel, "DS"), vec![0, 1]);
        assert_eq!(cell_rows(&panel, "OR"), vec![3]);
        assert!(cell_rows(&panel, "GH").is_empty());
        // 折叠行所属服务没有露出：告急格已展示 DS 与 KM，只剩 OR。
        assert_eq!(
            shown_providers(&panel, &summary),
            vec![Provider::Deepseek, Provider::Kimi]
        );
        assert_eq!(folded_rows(&panel, &summary), vec![3]);
    }

    #[test]
    fn folded_counts_services_and_ignores_normal_account_of_shown_service() {
        // A1、B1 告急合并成一格；A2 正常但同属已展示的 A 服务，不进 +N。
        let panel = Panel {
            rows: vec![
                detail(1, Provider::Deepseek, "A1", true, true),
                detail(2, Provider::Kimi, "B1", true, true),
                detail(3, Provider::Deepseek, "A2", false, true),
                detail(4, Provider::Openrouter, "C", false, true),
                detail(5, Provider::Glm, "D", false, true),
            ],
            ..panel()
        };
        let summary = mk_summary(&[("!", "2 个告急")], 2);
        // 告急详情仍只列告急账号。
        assert_eq!(cell_rows(&panel, URGENT_MARK), vec![0, 1]);
        assert_eq!(folded_rows(&panel, &summary), vec![3, 4]);
        // 折叠视图只包含未露出服务的账号。
        assert_eq!(view_rows(&panel, &summary, &View::Folded), vec![3, 4]);
    }

    #[test]
    fn left_click_view_respects_single_merged_and_folded_targets() {
        let panel = panel();
        let summary = mk_summary(&[("!", "2 个告急"), ("DS", "45%")], 1);
        // 单账号服务直接看该账号。
        assert_eq!(
            target_view(&panel, &summary, &Target::Cell("OR".to_owned())),
            Some(View::Account(4))
        );
        // 合并告急格看全部告急账号。
        assert_eq!(
            target_view(&panel, &summary, &Target::Cell(URGENT_MARK.to_owned())),
            Some(View::Urgent)
        );
        // 同服务多账号按服务聚合。
        let two = mk_summary(&[("DS", "45%"), ("OR", "¥4.2")], 0);
        assert_eq!(
            target_view(&panel, &two, &Target::Cell("DS".to_owned())),
            Some(View::Provider(Provider::Deepseek))
        );
        assert_eq!(
            target_view(&panel, &summary, &Target::Folded),
            Some(View::Folded)
        );
        // 没有对应账号的格不打开空窗。
        assert_eq!(
            target_view(&panel, &summary, &Target::Cell("GH".to_owned())),
            None
        );
        assert_eq!(target_view(&panel, &summary, &Target::None), None);
    }

    #[test]
    fn refresh_plan_requires_confirmation_and_keeps_original_account() {
        let panel = panel();
        let summary = mk_summary(&[("!", "2 个告急"), ("DS", "45%")], 1);
        // 单账号且有确认文案：原样带回面板里的账号。
        match refresh_plan(&panel, &summary, &Target::Cell("OR".to_owned())) {
            RefreshPlan::Single(row) => {
                assert_eq!(row.account, panel.rows[3].account);
                assert_eq!(
                    refresh_action(&row),
                    Some(Action::Refresh(panel.rows[3].account.clone()))
                );
            }
            other => panic!("expected single refresh, got {other:?}"),
        }
        // 多账号：先打开明细选择，不猜账号。
        assert_eq!(
            refresh_plan(&panel, &summary, &Target::Cell("DS".to_owned())),
            RefreshPlan::Group(View::Provider(Provider::Deepseek), 2)
        );
        assert_eq!(
            refresh_plan(&panel, &summary, &Target::Cell(URGENT_MARK.to_owned())),
            RefreshPlan::Group(View::Urgent, 2)
        );
        // 折叠入口多于一个账号时同样先选择。
        let only_ds = mk_summary(&[("DS", "45%")], 3);
        assert_eq!(
            refresh_plan(&panel, &only_ds, &Target::Folded),
            RefreshPlan::Group(View::Folded, 2)
        );
        // 没有确认文案时不能派发刷新。
        let mut silent = panel.clone();
        silent.rows[3].confirmation = None;
        assert_eq!(
            refresh_plan(&silent, &summary, &Target::Cell("OR".to_owned())),
            RefreshPlan::None
        );
        assert_eq!(refresh_action(&silent.rows[3]), None);
    }

    #[test]
    fn view_rows_filter_all_urgent_provider_folded_and_account() {
        let panel = panel();
        let summary = mk_summary(&[("!", "2 个告急"), ("DS", "45%")], 1);
        assert_eq!(view_rows(&panel, &summary, &View::All), vec![0, 1, 2, 3]);
        assert_eq!(view_rows(&panel, &summary, &View::Urgent), vec![1, 2]);
        assert_eq!(
            view_rows(&panel, &summary, &View::Provider(Provider::Deepseek)),
            vec![0, 1]
        );
        assert_eq!(view_rows(&panel, &summary, &View::Folded), vec![3]);
        assert_eq!(view_rows(&panel, &summary, &View::Account(3)), vec![2]);
        // 账号被删除后视图为空，不显示别的账号。
        assert!(view_rows(&panel, &summary, &View::Account(99)).is_empty());
    }

    #[test]
    fn hover_omits_ids_diagnostics_and_other_accounts() {
        let mut p = panel();
        p.preferences.mode = agentmochi_core::summary::SummaryMode::Ball;
        p.ball_account = Some(2);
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
        p.ball_account = Some(9);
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
        let lines = tooltip_lines(&p, &[2]);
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
        let merged = tooltip_lines(&p, &[2, 1]);
        assert_eq!(merged[0].plain(), "Codex  7 天  剩余 10%  预警");
    }

    #[test]
    fn merged_tips_have_a_short_account_budget_in_both_languages() {
        let mut p = panel();
        p.rows[0].account.alias = "研发&测试".into();
        p.rows[1].account.alias = "很长很长的账号别名超过十二个字符限制".into();
        assert!(row_title(&p.rows[1]).contains('…'));
        for (language, more) in [
            (Language::ZhCn, "另有 1 个账号"),
            (Language::EnUs, "+1 more"),
        ] {
            p.language = language;
            let lines = tooltip_lines(&p, &[0, 1, 2, 3]);
            assert_eq!(lines.len(), 4);
            assert_eq!(lines[0].label, "DeepSeek · 研发&测试");
            assert!(lines[1].label.ends_with('…'));
            assert_eq!(lines[3].label, more);
            assert!(lines.iter().all(|l| !l.plain().contains("ID")));
        }
        assert_eq!(truncate("短名", ALIAS_MAX_CHARS), "短名");
        assert_eq!(
            truncate("一二三四五六七八九十甲乙丙", ALIAS_MAX_CHARS)
                .chars()
                .count(),
            ALIAS_MAX_CHARS
        );
    }

    #[test]
    fn body_rows_only_keeps_selected_account_of_current_view() {
        let panel = panel();
        let summary = mk_summary(&[("!", "2 个告急")], 2);
        let rows = view_rows(&panel, &summary, &View::All);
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
        let rows = view_rows(&panel, &Summary::default(), &View::All);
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

    #[test]
    fn quiet_dot_and_guide_are_clickable_and_dot_matrix_maps_services() {
        let panel = panel();
        let quiet = mk_summary(&[(QUIET_DOT_MARK, "")], 0);
        assert_eq!(cell_rows(&panel, QUIET_DOT_MARK), vec![0, 1, 2, 3]);
        assert_eq!(
            target_view(&panel, &quiet, &Target::Cell(QUIET_DOT_MARK.to_owned())),
            Some(View::All)
        );
        let guide = mk_summary(&[(GUIDE_MARK, "轮播：请先置顶服务")], 4);
        assert_eq!(
            target_view(&panel, &guide, &Target::Cell(GUIDE_MARK.to_owned())),
            Some(View::All)
        );
        // 点阵每个服务环仍按服务标记定位到该服务的全部账号。
        let dots = mk_summary(&[("DS", "45%"), ("KM", "12%"), ("OR", "未知")], 0);
        assert_eq!(cell_rows(&panel, "DS"), vec![0, 1]);
        assert_eq!(
            target_view(&panel, &dots, &Target::Cell("OR".to_owned())),
            Some(View::Account(4))
        );
        assert_eq!(
            target_view(&panel, &dots, &Target::Cell("KM".to_owned())),
            Some(View::Account(3))
        );
        assert_eq!(
            target_view(&panel, &dots, &Target::Cell("DS".to_owned())),
            Some(View::Provider(Provider::Deepseek))
        );
    }
}
