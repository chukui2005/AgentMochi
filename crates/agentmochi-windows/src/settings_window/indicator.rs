//! Fixed-size choices. Only the form draft changes until Save.
use crate::{
    Panel, RingStyle,
    panels::{CARD_RADIUS, FOCUS, INK, LINE, PAPER, SUB},
    ring::{Face, Readout},
};
use agentmochi_core::{
    model::Account,
    summary::{Cell, IndicatorStyle, ProviderLayout, ProviderMode, Tone},
};
use agentmochi_ui::egui::*;

const STYLES: [IndicatorStyle; 3] = [
    IndicatorStyle::Ring,
    IndicatorStyle::Inline,
    IndicatorStyle::Progress,
];

pub(super) fn layout(
    ui: &mut Ui,
    en: bool,
    layout: &mut ProviderLayout,
    accounts: &[Account],
    private: bool,
) {
    use crate::panels::{ROW, row_rule};
    let tr = |zh, eng| if en { eng } else { zh };
    ui.horizontal(|u| {
        u.set_height(ROW);
        u.label(tr("展示方式", "Display"));
        u.with_layout(Layout::right_to_left(Align::Center), |u| {
            super::choice(
                u,
                &mut layout.mode,
                ProviderMode::Parallel,
                tr("并排", "Side by side"),
            );
            super::choice(
                u,
                &mut layout.mode,
                ProviderMode::Rotate,
                tr("10 秒轮换", "Rotate · 10 s"),
            );
            super::choice(u, &mut layout.mode, ProviderMode::Auto, tr("自动", "Auto"));
        });
    });
    row_rule(ui);
    ui.horizontal(|u| {
        u.set_height(ROW);
        u.label(tr("显示账号", "Accounts"));
        u.with_layout(Layout::right_to_left(Align::Center), |u| {
            if accounts.is_empty() && layout.follows_all() {
                u.label(RichText::new(tr("暂无账号", "No accounts yet")).color(SUB));
                return;
            }
            let all_label = tr("全部账号（含新增）", "All accounts, including new");
            let name = |a: &Account| {
                let mut text = if private || a.alias.is_empty() {
                    let number = accounts
                        .iter()
                        .filter(|b| b.provider == a.provider && b.id <= a.id)
                        .count();
                    format!(
                        "{} · {} {number}",
                        super::service_name(a.provider),
                        tr("账号", "Account")
                    )
                } else {
                    super::account_label(a, accounts.iter(), en)
                };
                if !a.enabled {
                    text.push_str(tr("（已停用）", " (disabled)"));
                }
                text
            };
            let selected: Vec<_> = accounts
                .iter()
                .filter(|a| layout.includes(a.provider, a.id))
                .collect();
            let summary = match selected.as_slice() {
                _ if layout.follows_all() => all_label.to_owned(),
                [] => tr("所选账号不可用", "Selection unavailable").into(),
                _ if !layout.providers.is_empty() => tr(
                    "沿用旧设置（每个服务一个账号）",
                    "Previous selection (one per service)",
                )
                .into(),
                [a] => name(a),
                rows if en => format!("{} accounts selected", rows.len()),
                rows => format!("已选 {} 个账号", rows.len()),
            };
            crate::panels::picker("taskbar-accounts", 320., 240.)
                .truncate()
                .selected_text(summary)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(u, |u| {
                    let mut all = layout.follows_all();
                    let can_follow_all = !all;
                    if check(u, &mut all, all_label, can_follow_all).changed() {
                        layout.account_ids = None;
                        layout.providers.clear();
                    }
                    u.separator();
                    for account in accounts {
                        let mut on = layout.account_ids.is_some()
                            && layout.includes(account.provider, account.id);
                        let editable = !on || selected.len() > 1;
                        let response =
                            u.push_id(account.id, |u| check(u, &mut on, &name(account), editable));
                        if response.inner.changed() {
                            let mut ids = Vec::new();
                            if layout.account_ids.is_some() {
                                ids.extend(
                                    selected.iter().map(|a| a.id).filter(|id| *id != account.id),
                                );
                            }
                            if on {
                                ids.push(account.id);
                            }
                            ids.sort_unstable();
                            layout.account_ids = Some(ids);
                            layout.providers.clear();
                        }
                    }
                });
        });
    });
}

fn check(ui: &mut Ui, value: &mut bool, name: &str, editable: bool) -> Response {
    let (id, bounds) = ui.allocate_space(vec2(ui.available_width(), 32.));
    let mut job = text::LayoutJob::simple_singleline(name.into(), FontId::proportional(14.), INK);
    job.wrap.max_rows = 1;
    job.wrap.max_width = (bounds.width() - 28.).max(1.);
    job.wrap.break_anywhere = true;
    let label = ui.painter().layout_job(job);
    let mut res = ui.interact(
        bounds,
        id,
        if editable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if res.clicked()
        && res
            .interact_pointer_pos()
            .is_none_or(|pos| bounds.contains(pos))
    {
        *value = !*value;
        res.mark_changed();
    }
    res.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, editable, *value, name));
    if res.gained_focus() {
        res.scroll_to_me(None);
    }
    let box_rect = Rect::from_center_size(bounds.left_center() + vec2(8., 0.), vec2(16., 16.));
    if label.elided {
        res = res.on_hover_text(name);
    }
    let p = ui.painter();
    if res.hovered() && editable {
        p.rect_filled(bounds, 4., Color32::from_black_alpha(9));
    }
    if *value {
        p.rect_filled(
            box_rect,
            4.,
            if crate::glass::contrast() { INK } else { FOCUS },
        );
        let c = box_rect.center();
        let joint = c + vec2(-1., 3.);
        p.line_segment([c - vec2(4., 0.), joint], (1.6, PAPER));
        p.line_segment([joint, c + vec2(4., -3.)], (1.6, PAPER));
    } else {
        p.rect_stroke(box_rect, 4., (1., SUB), StrokeKind::Inside);
    }
    if editable && res.hovered() {
        p.rect_filled(box_rect, 4., Color32::from_black_alpha(16));
    }
    p.galley(
        bounds.left_center() + vec2(23., -label.size().y / 2.),
        label,
        INK,
    );
    if res.has_focus() {
        p.rect_stroke(bounds.expand(2.), 5., (1., FOCUS), StrokeKind::Outside);
    }
    res
}

#[test]
fn focused_account_responds_to_space() {
    let mut surface = agentmochi_ui::surface::Surface::default();
    let mut selected = false;
    surface.frame(240, 60, 1., |u| {
        check(u, &mut selected, "Codex", true).request_focus();
    });
    surface.input.events = vec![Event::Key {
        key: Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }];
    surface.frame(240, 60, 1., |u| {
        check(u, &mut selected, "Codex", true);
    });
    assert!(selected);
}

pub(super) fn picker(ui: &mut Ui, en: bool, selected: &mut IndicatorStyle) {
    let tr = |zh, eng| if en { eng } else { zh };
    let names = [
        tr("用量环", "Usage ring"),
        tr("单行", "Single line"),
        tr("进度条", "Progress bar"),
    ];
    ui.label(RichText::new(tr("显示样式", "Indicator style")).color(INK));
    ui.add_space(5.);
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 104.));
    let gap = 12.;
    let width = (row.width() - 2. * gap) / 3.;
    let options = STYLES.map(|style| ui.id().with(("indicator", style)));
    let responses = std::array::from_fn::<_, 3, _>(|i| {
        let origin = row.min + vec2((width + gap) * i as f32, 0.);
        let rect = Rect::from_min_size(origin, vec2(width, row.height()));
        let mut res = ui.interact(rect, options[i], Sense::click());
        // Avoid egui's expanded pointer hit area in the gaps between cards.
        if res.clicked()
            && res.interact_pointer_pos().is_none_or(|p| rect.contains(p))
            && *selected != STYLES[i]
        {
            *selected = STYLES[i];
            res.mark_changed();
        }
        if res.gained_focus() {
            res.scroll_to_me(None);
        }
        res
    });
    for (i, res) in responses.iter().enumerate() {
        let on = *selected == STYLES[i];
        res.widget_info(|| {
            WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, names[i])
        });
        let r = res.rect;
        let p = ui.painter();
        let over =
            res.hovered() && ui.input(|s| s.pointer.hover_pos().is_some_and(|pos| r.contains(pos)));
        let outline = if on {
            (1.5, FOCUS)
        } else if over {
            (1., agentmochi_ui::palette::FAINT)
        } else {
            (1., LINE)
        };
        p.rect(r, CARD_RADIUS, PAPER, outline, StrokeKind::Inside);
        if over {
            p.rect_filled(
                r,
                CARD_RADIUS,
                Color32::from_black_alpha(if res.is_pointer_button_down_on() {
                    10
                } else {
                    4
                }),
            );
        }
        if res.has_focus() {
            p.rect_stroke(
                r.expand(2.),
                CARD_RADIUS + 2,
                (1., FOCUS),
                StrokeKind::Outside,
            );
        }
        if on {
            let tick = r.right_top() + vec2(-17., 16.);
            p.line_segment([tick + vec2(-5., 0.), tick + vec2(-1., 4.)], (2., FOCUS));
            p.line_segment([tick + vec2(-1., 4.), tick + vec2(6., -4.)], (2., FOCUS));
        }
        preview(ui, STYLES[i], "CL", r.center_top() + vec2(0., 37.), 30.);
        p.text(
            r.center_bottom() - vec2(0., 24.),
            Align2::CENTER_CENTER,
            names[i],
            FontId::proportional(14.),
            INK,
        );
    }

    ui.add_space(6.);
    let (_, examples) = ui.allocate_space(vec2(ui.available_width(), 44.));
    let p = ui.painter();
    p.text(
        examples.left_center(),
        Align2::LEFT_CENTER,
        tr("读数示例", "Examples"),
        FontId::proportional(13.),
        SUB,
    );
    let ring = *selected == IndicatorStyle::Ring;
    for (i, (name, mark)) in [("Codex", "CX"), ("DeepSeek", "DS")]
        .into_iter()
        .enumerate()
    {
        let left =
            examples.left_center() + vec2(122. + i as f32 * (examples.width() - 122.) / 2., 0.);
        let caption = if ring {
            [
                tr("Codex    短 75% · 长 42%", "Codex    75% / 42%"),
                tr("DeepSeek    余额", "DeepSeek    Balance"),
            ][i]
        } else {
            name
        };
        p.text(
            left + vec2(36., 0.),
            Align2::LEFT_CENTER,
            caption,
            FontId::proportional(13.),
            SUB,
        );
        let x = if ring { 12. } else { [132., 165.][i] };
        preview(ui, *selected, mark, left + vec2(x, 0.), 24.);
    }
}

// Render public, fictional examples with the taskbar painter. The small textures
// are cached only for this settings window, independent of the monitored accounts.
fn preview(ui: &Ui, style: IndicatorStyle, mark: &str, center: Pos2, height: f32) {
    let id = Id::new(("indicator-preview", style, mark));
    let cached = ui.ctx().data_mut(|d| d.get_temp::<TextureHandle>(id));
    let texture = cached.unwrap_or_else(|| {
        let mut panel = Panel::default();
        panel.preferences.indicator_style = style;
        let mut item = crate::Indicator::default();
        panel.summary.visible = true;
        let percent = match mark {
            "CX" => {
                item.ring_style = RingStyle::Split([(75, Tone::Green), (42, Tone::Green)]);
                Some(42)
            }
            "DS" => {
                item.ring_style = RingStyle::Balance;
                item.amount = Some("¥12.30".into());
                None
            }
            _ => Some(64),
        };
        panel.indicators.push(item);
        panel.summary.cells.push(Cell {
            mark: mark.into(),
            text: String::new(),
            percent,
            tone: Tone::Green,
        });
        let readout = Readout::from_panel(&panel);
        let width = readout.as_ref().map_or(24, |v| v.width_dip) as usize * 3;
        let mut bytes =
            Face::from_panel(&panel, true).indicator_pixels(readout.as_ref(), width, 72, false);
        for pixel in bytes.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let image = ColorImage::from_rgba_premultiplied([width, 72], &bytes);
        let t = ui.ctx().load_texture(mark, image, TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    let size = texture.size_vec2() * (height / 72.);
    ui.painter().image(
        texture.id(),
        Rect::from_center_size(center, size),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_ui::surface::Surface;

    #[test]
    fn tab_then_space_or_enter_selects_the_focused_style() {
        let mut s = Surface::default();
        let mut value = IndicatorStyle::Progress;
        let mut press = |key: Option<Key>| {
            if let Some(key) = key {
                s.input.events.push(Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            for _ in 0..2 {
                s.frame(600, 330, 1., |ui| picker(ui, false, &mut value));
            }
            value
        };
        press(None);
        for (i, style) in STYLES.iter().enumerate() {
            press(Some(Key::Tab));
            assert_eq!(
                press(Some(if i == 1 { Key::Enter } else { Key::Space })),
                *style
            );
        }
    }
}
