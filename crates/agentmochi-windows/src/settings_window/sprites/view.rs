use super::*;
use agentmochi_core::alerts::EventKind;
use agentmochi_ui::egui::{self, Color32, FontId, Pos2, Rect, StrokeKind, UiBuilder, pos2};

const PREVIEWS: [(EventKind, &str, &str); 3] = [
    (EventKind::Sleepy, "打哈欠", "Yawn"),
    (EventKind::Wilted, "失力", "Slump"),
    (EventKind::Panic, "惊讶", "Startle"),
];

fn note(ui: &mut Ui, s: impl Into<String>) {
    ui.add(Label::new(RichText::new(s.into()).size(13.).color(SUB)).wrap());
}

fn install_result(counts: queue::InstallCounts, en: bool) -> String {
    let mut parts = Vec::new();
    for (n, zh, eng) in [
        (counts.installed, "已安装", "installed"),
        (counts.failed, "失败", "failed"),
        (counts.cancelled, "已取消", "cancelled"),
    ] {
        if n > 0 {
            parts.push(if en {
                format!("{n} {eng}")
            } else {
                format!("{zh} {n} 套")
            });
        }
    }
    parts.join("  ·  ")
}

fn footer_note(batch: Option<queue::InstallCounts>, notice: &str, en: bool) -> String {
    // An earlier settings or refresh notice can live for the entire session.
    // It must not conceal the result of the user's most recent download.
    if let Some(counts) = batch {
        install_result(counts, en)
    } else if !notice.is_empty() {
        notice.to_owned()
    } else if en {
        "Preview right after installation.".into()
    } else {
        "安装后即可预览，无需保存。".into()
    }
}

// Keep the download size in one column, independent of how many controls the row
// offers. A narrow window can reclaim the second line for the service description.
fn pack_text(ui: &Ui, bounds: Rect, name: &str, status: &str, detail: &str, size: &str) -> bool {
    let painter = ui
        .painter()
        .with_clip_rect(bounds.intersect(ui.clip_rect()));
    let y = bounds.center().y;
    let compact = bounds.width() < 300.;
    let amount = painter.text(
        pos2(bounds.right(), if compact { y - 9. } else { y }),
        egui::Align2::RIGHT_CENTER,
        size,
        FontId::proportional(13.),
        SUB,
    );
    let width = (amount.left() - bounds.left() - 14.).max(0.);
    let mut title =
        egui::text::LayoutJob::simple_singleline(name.into(), FontId::proportional(15.), INK);
    if !status.is_empty() {
        title.append(
            status,
            10.,
            egui::TextFormat::simple(FontId::proportional(13.), SUB),
        );
    }
    let mut truncated = false;
    let description =
        egui::text::LayoutJob::simple_singleline(detail.into(), FontId::proportional(13.), SUB);
    for (mut job, limit, center) in [
        (title, width, y - 9.),
        (
            description,
            if compact { bounds.width() } else { width },
            y + 10.,
        ),
    ] {
        if limit < 16. {
            truncated = true;
            continue;
        }
        job.wrap.max_rows = 1;
        job.wrap.max_width = limit;
        job.wrap.break_anywhere = true;
        let line = painter.layout_job(job);
        truncated |= line.elided;
        let origin = pos2(bounds.left(), center - line.size().y * 0.5);
        painter.galley(origin, line, INK);
    }
    truncated
}

fn button(ui: &mut Ui, enabled: bool, label: &str) -> egui::Response {
    sized_button(ui, enabled, label, 62.)
}

fn sized_button(ui: &mut Ui, enabled: bool, label: &str, width: f32) -> egui::Response {
    let r = ui.add_enabled(
        enabled,
        Button::new(label)
            .min_size(vec2(width, 28.))
            .corner_radius(CONTROL_RADIUS),
    );
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect.expand(1.),
            CONTROL_RADIUS,
            (1., FOCUS),
            StrokeKind::Outside,
        );
    }
    r
}

#[cfg(test)]
#[test]
fn pack_columns_fit_both_languages_and_elide_only_oversize_details() {
    use agentmochi_ui::surface::Surface;
    let mut surface = Surface::default();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(300., 44.));
    let mut form = Form::default();
    for scale in [1., 1.25, 1.5, 2.] {
        surface.frame(
            (320. * scale) as usize,
            (48. * scale) as usize,
            scale,
            |ui| {
                for p in Pack::ALL {
                    for en in [false, true] {
                        for configured in [false, true] {
                            form.links.0[p as usize].configured = configured;
                            let detail = form.description(p, en);
                            let status = if en { "Recommended" } else { "推荐" };
                            assert!(
                                !pack_text(
                                    ui,
                                    bounds,
                                    p.name(en),
                                    status,
                                    &detail,
                                    &mib(p.info().bytes)
                                ),
                                "{scale}x {detail}"
                            );
                        }
                    }
                }
                assert!(pack_text(
                    ui,
                    bounds,
                    "Kimi",
                    "",
                    &"X".repeat(100),
                    "21.15 MiB"
                ));
            },
        );
    }
}

#[cfg(test)]
#[test]
fn recommendation_shortcut_only_selects_and_disappears_in_private_mode() {
    use agentmochi_core::sprites::Link;
    use agentmochi_ui::{
        egui::{Event, PointerButton},
        surface::Surface,
    };
    for en in [false, true] {
        let mut form = Form::default();
        form.jobs.ready = true;
        form.jobs.service = Some(std::sync::Arc::new(|_, _, _| Err(Problem::Network)));
        let link = Link {
            configured: true,
            until: 60,
            ..Default::default()
        };
        form.links.0[Pack::ChatGpt as usize] = link;
        form.links.0[Pack::DeepSeek as usize] = link;
        let mut surface = Surface::default();
        for private in [false, true] {
            form.privacy(private);
            let pos = pos2(438., 17.);
            surface.input.events.push(Event::PointerMoved(pos));
            for pressed in [None, Some(true), Some(false), None] {
                if let Some(pressed) = pressed {
                    surface.input.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                surface.frame(570, 40, 1., |ui| form.toolbar(ui, en));
            }
            assert_eq!(form.selecting, !private);
            if private {
                assert!(form.selected().is_empty());
            } else {
                assert_eq!(form.selected(), [Pack::ChatGpt, Pack::DeepSeek]);
            }
            assert!(!form.jobs.busy());
        }
    }
}

#[cfg(test)]
#[test]
fn selection_box_excludes_spacing_portrait_and_label() {
    use agentmochi_ui::{
        egui::{Event, PointerButton},
        surface::Surface,
    };
    let mut form = Form::default();
    form.jobs.ready = true;
    form.begin_selection(false);
    let mut surface = Surface::default();
    for (pos, count) in [
        (pos2(10., 9.), 0),
        (pos2(24., 22.), 0),
        (pos2(31., 22.), 0),
        (pos2(82., 22.), 0),
        (pos2(10., 22.), 1),
        (pos2(24., 22.), 1),
        (pos2(10., 22.), 0),
    ] {
        surface.input.events.push(Event::PointerMoved(pos));
        for pressed in [None, Some(true), Some(false), None] {
            if let Some(pressed) = pressed {
                surface.input.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
            surface.frame(520, 44, 1., |ui| {
                assert!(form.row(ui, Pack::ChatGpt, false).is_none());
            });
        }
        assert_eq!(form.selected().len(), count, "{pos:?}");
    }
}

#[cfg(test)]
#[test]
fn completed_download_reports_only_outcomes_in_that_batch() {
    let counts = queue::InstallCounts {
        installed: 2,
        failed: 1,
        cancelled: 0,
    };
    assert_eq!(install_result(counts, false), "已安装 2 套  ·  失败 1 套");
    assert_eq!(install_result(counts, true), "2 installed  ·  1 failed");
    assert_eq!(
        footer_note(Some(counts), "已保存", false),
        "已安装 2 套  ·  失败 1 套"
    );
    assert_eq!(footer_note(None, "Saved", true), "Saved");
    let stopped = queue::InstallCounts {
        installed: 1,
        failed: 0,
        cancelled: 2,
    };
    assert_eq!(
        install_result(stopped, false),
        "已安装 1 套  ·  已取消 2 套"
    );
    assert_eq!(install_result(stopped, true), "1 installed  ·  2 cancelled");
}

#[cfg(test)]
#[test]
fn action_button_supports_tab_and_enter_at_stable_size() {
    use agentmochi_ui::{
        egui::{Event, Key, Modifiers},
        surface::Surface,
    };
    let mut surface = Surface::default();
    let mut draw = |key: Option<Key>| {
        if let Some(key) = key {
            surface.input.events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        let mut state = None;
        surface.frame(200, 100, 1., |u| {
            let r = button(u, true, "Install");
            state = Some((r.rect, r.has_focus(), r.clicked()));
        });
        state.unwrap()
    };
    let initial = draw(None);
    draw(Some(Key::Tab));
    let focused = draw(None);
    assert!(focused.1);
    assert_eq!(initial.0, focused.0);
    assert!(draw(Some(Key::Enter)).2);
}

impl Form {
    fn summary(&self, en: bool) -> String {
        let (mut count, mut size) = (0, 0);
        for local in &self.jobs.local {
            if local.state == State::Installed {
                count += 1;
            }
            size += local.bytes;
        }
        if !self.jobs.ready || self.jobs.local.iter().any(|l| l.state == State::Unchecked) {
            return if en {
                "Checking local packs…"
            } else {
                "正在检查本地皮肤…"
            }
            .into();
        }
        let total = Pack::ALL.len();
        let mut summary = if en {
            format!("{count} / {total} installed")
        } else {
            format!("已安装 {count} / {total} 套")
        };
        if size > 0 {
            summary.push_str("  ·  ");
            summary.push_str(&mib(size));
        }
        summary
    }

    fn toolbar(&mut self, u: &mut Ui, en: bool) {
        let t = |zh, eng| if en { eng } else { zh };
        let free = !self.jobs.busy();
        let stacked = !self.selecting && u.available_width() < 550.;
        if stacked {
            u.label(RichText::new(self.summary(en)).size(14.).color(INK));
        }
        u.horizontal(|u| {
            u.set_height(34.);
            if self.selecting {
                if !self.private
                    && self.count() > 0
                    && button(u, free, t("选中推荐", "Select recommended")).clicked()
                {
                    self.pick(true);
                }
                if button(u, free, t("全选可安装", "Select all available")).clicked() {
                    self.pick(false);
                }
                if button(u, free && !self.chosen.is_empty(), t("清空", "Clear")).clicked() {
                    self.chosen.clear();
                }
            } else {
                if !stacked {
                    u.label(RichText::new(self.summary(en)).size(14.).color(INK));
                }
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    if button(
                        u,
                        free && self.available().next().is_some(),
                        t("自选安装", "Select packs"),
                    )
                    .clicked()
                    {
                        self.begin_selection(false);
                    }
                    if self.count() > 0
                        && button(u, free, t("选中推荐", "Select recommended")).clicked()
                    {
                        self.begin_selection(true);
                    }
                    let failed = self.jobs.failed();
                    if !failed.is_empty()
                        && button(u, free, t("重试失败项", "Retry failed")).clicked()
                    {
                        self.jobs.submit(Job::Install, failed);
                    }
                });
            }
        });
    }

    pub fn draw(
        &mut self,
        ui: &mut Ui,
        en: bool,
        enabled: &mut bool,
        notice: &str,
    ) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let labels = labels(if en { Language::EnUs } else { Language::ZhCn });
        let mut action = None;
        body(ui, "sprite-catalog", |u| {
            group(u, |u| {
                // The top 46 px belong to the Win32 title bar. Keep both
                // actions inside the row, clear of the switch hit target.
                let slot = toggle(u, labels.character, enabled);
                let mut tools = u.new_child(
                    UiBuilder::new()
                        .max_rect(slot)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                let r = button(&mut tools, self.local_available(), labels.skin_note);
                if r.clicked() {
                    action = Some(Command::Skin(r.rect.left_bottom()));
                }
                if button(&mut tools, true, t("提醒位置", "Alert position")).clicked() {
                    action = Some(Command::Position);
                }
                if self.jobs.writing() {
                    note(u, t("正在更新本地皮肤…", "Updating local skin…"));
                } else if let Some((provider, ok)) = self.jobs.local_outcome {
                    let name = service_name(provider);
                    let message = match (ok, en) {
                        (true, true) => {
                            format!("{name} will use the updated skin on the next alert.")
                        }
                        (true, false) => format!("{name} 皮肤已更新，下次提醒时生效。"),
                        (false, true) => format!(
                            "Could not update {name}. Check the skin files and write access."
                        ),
                        (false, false) => format!("{name} 皮肤更新失败，请检查文件和写入权限。"),
                    };
                    u.label(RichText::new(message).size(13.).color(INK));
                }
                if !*enabled {
                    note(
                        u,
                        t(
                            "预警动画已关闭，已安装的皮肤仍可预览。",
                            "Alert animations are off. Installed packs can still be previewed.",
                        ),
                    );
                }
            });
            self.toolbar(u, en);
            group(u, |u| {
                for (index, p) in Pack::ALL.into_iter().enumerate() {
                    if index > 0 {
                        u.painter().hline(
                            u.available_rect_before_wrap().x_range(),
                            u.next_widget_position().y - 2.,
                            (1., LINE),
                        );
                    }
                    u.push_id(p.info().id, |u| {
                        if let Some(cmd) = self.row(u, p, en) {
                            action = Some(cmd);
                        }
                    });
                }
            });
            note(
                u,
                t(
                    "仅在安装时从 GitHub 下载所选皮肤。移除下载包会保留本地导入的皮肤。",
                    "Only selected packs are fetched from GitHub. Removing one keeps your imported skins.",
                ),
            );
        });
        if self.jobs.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(90));
        }
        if let Some(cmd) = self.bottom(ui, en, notice) {
            action = Some(cmd);
        }
        action
    }

    fn row(&mut self, u: &mut Ui, p: Pack, en: bool) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let info = p.info();
        let name = p.name(en);
        let i = p as usize;
        let local = self.jobs.local[i];
        let recommended = self.recommended(p);
        let busy = self.jobs.busy();
        let error = self.jobs.errors[i];
        let mut action = None;
        let selecting = self.selecting;
        let (_, row) = u.allocate_space(vec2(u.available_width(), 44.));
        let mut x = row.left();
        if selecting && self.jobs.installable(p) {
            let mut selected = self.chosen.contains(&p);
            let r = Rect::from_center_size(row.left_center() + vec2(10., 0.), vec2(20., 20.));
            u.scope_builder(
                UiBuilder::new()
                    .max_rect(r)
                    .layout(Layout::left_to_right(Align::Center)),
                |u| {
                    // egui otherwise reserves a 32 px hit area for a 14 px glyph.
                    // Match both to the box, clear of the portrait and label.
                    let style = u.style_mut();
                    style.spacing.interact_size.y = r.height();
                    style.spacing.icon_width = r.width();
                    let widgets = &mut style.visuals.widgets;
                    for w in [
                        &mut widgets.inactive,
                        &mut widgets.hovered,
                        &mut widgets.active,
                    ] {
                        w.corner_radius = 4.into();
                        w.bg_stroke.color = if selected { INK } else { SUB };
                        w.fg_stroke =
                            egui::Stroke::new(1.8_f32, if selected { PAPER } else { INK });
                        if selected {
                            w.bg_fill = INK;
                        }
                    }
                    let res = u.add_enabled(!busy, egui::Checkbox::without_text(&mut selected));
                    if res.has_focus() {
                        u.painter().rect_stroke(
                            r.expand(2.),
                            CONTROL_RADIUS,
                            (1., FOCUS),
                            StrokeKind::Outside,
                        );
                    }
                    if res.gained_focus() {
                        res.scroll_to_me(None);
                    }
                    res.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Checkbox,
                            res.enabled(),
                            selected,
                            name,
                        )
                    });
                    if res.changed() {
                        u.ctx().request_repaint();
                        if selected {
                            self.chosen.insert(p);
                        } else {
                            self.chosen.remove(&p);
                        }
                    }
                },
            );
        }
        if selecting {
            x += 30.;
        }
        let image = Rect::from_center_size(pos2(x + 18., row.center().y), vec2(36., 36.));
        if u.is_rect_visible(row)
            && let Some(texture) = portraits::get(u.ctx(), p)
        {
            u.painter().image(
                texture.id(),
                image,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        x += 48.;
        let mut right = row.right();
        if !selecting {
            let rect = Rect::from_min_max(pos2(row.right() - 230., row.top()), row.max);
            u.scope_builder(
                UiBuilder::new()
                    .max_rect(rect)
                    .layout(Layout::right_to_left(Align::Center)),
                |u| {
                    u.spacing_mut().item_spacing.x = 8.;
                    action = self.row_actions(u, p, en);
                    right = (u.cursor().right() - 4.).min(row.right() - 196.);
                },
            );
        }
        let status = if self.jobs.queued(p) {
            ""
        } else if matches!(error, Some((Job::Install, _))) {
            t("安装失败", "Install failed")
        } else {
            match local.state {
                State::Installed => t("已安装", "Installed"),
                State::Damaged => t("已损坏", "Damaged"),
                State::Unchecked => t("检查中", "Checking"),
                State::Missing if recommended => t("推荐", "Recommended"),
                _ => "",
            }
        };
        let bounds = Rect::from_min_max(pos2(x, row.top()), pos2(right.max(x), row.bottom()));
        let progress = self.jobs.progress().filter(|active| active.pack == p);
        let detail = match progress {
            Some(a) if !a.stopping && a.bytes < info.bytes => {
                format!(
                    "{} {}%",
                    t("下载中", "Downloading"),
                    a.bytes * 100 / info.bytes
                )
            }
            _ => self.description(p, en),
        };
        if pack_text(u, bounds, name, status, &detail, &mib(info.bytes)) {
            u.interact(bounds, u.id().with("details"), egui::Sense::hover())
                .on_hover_text(format!("{name}  {status}\n{detail}"));
        }
        if let Some(active) = progress {
            let progress = active.bytes as f32 / info.bytes as f32;
            let bar =
                Rect::from_min_size(pos2(x, row.bottom() - 2.), vec2((right - x).max(0.), 2.));
            u.painter().rect_filled(bar, 1., LINE);
            u.painter().rect_filled(
                Rect::from_min_size(bar.min, vec2(bar.width() * progress.min(1.), 2.)),
                1.,
                INK,
            );
        }
        if local.custom {
            note(
                u,
                t(
                    "正在使用自定义皮肤。这里的预览只播放下载包。",
                    "Custom skin takes priority. Preview here plays the download.",
                ),
            );
        }
        if let Some((_, issue)) = error
            && !self.jobs.queued(p)
        {
            note(u, problem(issue, en));
        }
        if self.confirm == Some(p) {
            let size = mib(local.bytes);
            u.horizontal(|u| {
                u.label(if en {
                    format!("Remove {name} and free {size}?")
                } else {
                    format!("移除 {name}，释放 {size}？")
                });
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    if button(u, !busy, t("确认移除", "Remove")).clicked() {
                        self.jobs.submit(Job::Remove, [p]);
                        self.confirm = None;
                    }
                    if button(u, true, t("取消", "Cancel")).clicked() {
                        self.confirm = None;
                    }
                });
            });
        }
        action
    }

    fn row_actions(&mut self, u: &mut Ui, p: Pack, en: bool) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let main_width = if en { 90. } else { 82. };
        let free = !self.jobs.busy();
        let local = self.jobs.local[p as usize];
        let error = self.jobs.errors[p as usize];
        let mut action = None;
        if self.jobs.queued(p) {
            if self
                .jobs
                .progress()
                .is_some_and(|a| a.pack == p && !a.stopping)
                && sized_button(u, true, t("取消", "Cancel"), main_width).clicked()
            {
                self.jobs.cancel();
            }
        } else if let Some((job, _)) = error
            && job != Job::Install
        {
            if sized_button(u, free, t("重试", "Retry"), main_width).clicked() {
                match job {
                    Job::Inspect { .. } => self.refresh(),
                    Job::Remove => self.confirm = Some(p),
                    _ => {
                        self.jobs.submit(job, [p]);
                    }
                }
            }
        } else if local.state == State::Installed {
            picker(("manage", p.info().id), main_width, 110.)
                .selected_text(t("管理", "Manage"))
                .show_ui(u, |u| {
                    if self.can_connect(p)
                        && let Some(provider) = p.info().provider
                        && u.button(t("去连接", "Connect")).clicked()
                    {
                        action = Some(if self.links.0[p as usize].configured {
                            Command::ConnectService(provider)
                        } else {
                            Command::Add(provider)
                        });
                        u.close();
                    }
                    if u.add_enabled(free, Button::new(t("移除下载包…", "Remove pack…")))
                        .clicked()
                    {
                        self.confirm = Some(p);
                        u.close();
                    }
                });
            picker(("preview", p.info().id), 86., 150.)
                .selected_text(t("预览", "Preview"))
                .show_ui(u, |u| {
                    for (kind, zh, eng) in PREVIEWS {
                        if u.button(t(zh, eng)).clicked() {
                            action = Some(Command::Preview(Some((p, kind))));
                            u.close();
                        }
                    }
                });
        } else {
            let text = if error.is_some() {
                t("重试", "Retry")
            } else if local.state == State::Damaged {
                t("修复", "Repair")
            } else {
                t("安装", "Install")
            };
            if sized_button(u, free && self.jobs.installable(p), text, main_width).clicked() {
                self.jobs.submit(Job::Install, [p]);
            }
            if self.recommended(p) && sized_button(u, free, t("暂不", "Dismiss"), 86.).clicked() {
                self.jobs.submit(Job::Dismiss, [p]);
            }
            if local.state == State::Damaged
                && sized_button(u, free, t("移除", "Remove"), 86.).clicked()
            {
                self.confirm = Some(p);
            }
        }
        action
    }

    pub fn inline_row(&mut self, u: &mut Ui, provider: Provider, en: bool) {
        let Some(p) = self.inline.filter(|p| {
            !self.private && p.info().provider == Some(provider) && self.links.active(*p, self.now)
        }) else {
            return;
        };
        let t = |zh, eng| if en { eng } else { zh };
        let name = p.name(en);
        let size = mib(p.info().bytes);
        let local = self.jobs.local[p as usize];
        let error = self.jobs.errors[p as usize];
        group(u, |u| {
            u.horizontal(|u| {
                u.set_height(ROW);
                let label = if self.jobs.queued(p) {
                    format!("{name}  ·  {}", self.description(p, en))
                } else if local.state == State::Installed {
                    if en {
                        format!("{name} installed")
                    } else {
                        format!("{name} 精灵已安装")
                    }
                } else if en {
                    format!("Get the {name} sprite  ·  {size}")
                } else {
                    format!("可安装 {name} 精灵  ·  {size}")
                };
                u.label(label);
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    if self.jobs.queued(p) {
                        if button(u, true, t("取消", "Cancel")).clicked() {
                            self.cancel();
                        }
                    } else if local.state == State::Installed {
                        if button(u, true, t("完成", "Done")).clicked() {
                            self.hide_offer();
                        }
                    } else {
                        let free = !self.jobs.busy();
                        if button(u, free, t("暂不", "Dismiss")).clicked() {
                            self.jobs.submit(Job::Dismiss, [p]);
                        }
                        if button(
                            u,
                            free,
                            if error.is_some() {
                                t("重试", "Retry")
                            } else {
                                t("安装", "Install")
                            },
                        )
                        .clicked()
                        {
                            self.jobs.submit(Job::Install, [p]);
                        }
                    }
                });
            });
            if let Some((_, e)) = error
                && !self.jobs.queued(p)
            {
                note(u, problem(e, en));
            }
        });
        if self.jobs.busy() {
            u.ctx().request_repaint_after(Duration::from_millis(90));
        }
    }

    fn bottom(&mut self, ui: &mut Ui, en: bool, notice: &str) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let mut action = None;
        footer(ui, |u| {
            if self.confirm_close {
                if primary(u, t("继续下载", "Keep downloading")).clicked() {
                    action = self.close_choice(false);
                }
                if button(u, true, t("取消下载并关闭", "Cancel and close")).clicked() {
                    action = self.close_choice(true);
                }
                note(u, t("下载尚未结束", "Download in progress"));
            } else if let Some(progress) = self.jobs.progress() {
                if button(u, !progress.stopping, t("取消下载", "Cancel download")).clicked() {
                    self.cancel();
                }
                let label = if progress.stopping {
                    t("取消中…", "Stopping…").into()
                } else {
                    format!(
                        "{}/{}   {}   {} / {}",
                        progress.current,
                        progress.total,
                        progress.pack.name(en),
                        mib(progress.bytes),
                        mib(progress.pack.info().bytes)
                    )
                };
                note(u, label);
            } else if self.selecting {
                let chosen = self.selected();
                let size = mib(chosen.iter().map(|p| p.info().bytes).sum());
                u.add_enabled_ui(!self.jobs.busy() && !chosen.is_empty(), |u| {
                    if primary(u, t("安装所选", "Install selected")).clicked() {
                        self.install_selected();
                    }
                });
                if button(u, true, t("取消", "Cancel")).clicked() {
                    self.end_selection();
                }
                let n = chosen.len();
                note(
                    u,
                    if en {
                        format!("{n} selected  ·  {size}")
                    } else {
                        format!("已选 {n} 套  ·  {size}")
                    },
                );
            } else {
                if primary(u, t("保存提醒设置", "Save alert settings")).clicked() {
                    self.jobs.last_install = None;
                    action = Some(Command::Save);
                }
                if button(u, true, t("关闭", "Close")).clicked() {
                    action = Some(Command::Close);
                }
                note(u, footer_note(self.jobs.last_install, notice, en));
            }
        });
        action
    }
}
