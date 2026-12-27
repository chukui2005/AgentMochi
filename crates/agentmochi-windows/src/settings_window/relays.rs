use super::*;
use crate::services::{RelayJob as Job, RelayResult as Response, Relays};
use agentmochi_core::relay::{Kind, Problem, Reading, Record, Site};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use zeroize::{Zeroize, Zeroizing};

#[derive(Default)]
enum Page {
    #[default]
    List,
    Edit,
    Confirm,
    Preview(Reading),
    Refresh(Record),
    Remove(Record),
}

#[derive(Default)]
pub(super) struct Form {
    pub service: Option<Relays>,
    pending: Option<Receiver<Result<Response, Problem>>>,
    rows: Vec<Record>,
    site: Site,
    key: Zeroizing<String>,
    page: Page,
    selected: Option<u64>,
    error: Option<Problem>,
    reload: bool,
}
fn hint(u: &mut Ui, text: impl Into<String>) {
    u.add(Label::new(RichText::new(text.into()).size(13.).color(SUB)).wrap());
}
fn tr(en: bool) -> impl Fn(&'static str, &'static str) -> &'static str {
    move |zh, eng| if en { eng } else { zh }
}
fn paths(kind: Kind) -> &'static str {
    match kind {
        Kind::Auto => {
            "/api/usage/token/   ·   /v1/usage   ·   /dashboard/billing/subscription   ·   /dashboard/billing/usage"
        }
        Kind::NewApi => "/api/usage/token/",
        Kind::Sub2Api => "/v1/usage",
        Kind::OneApi => "/dashboard/billing/subscription   ·   /dashboard/billing/usage",
        Kind::Custom => "",
    }
}

impl Form {
    pub fn clear(&mut self) {
        self.key.zeroize();
        self.page = Page::List;
        self.site = Site::default();
        self.error = None;
    }
    pub fn finish(&mut self) {
        self.clear();
        if let Some(rx) = self.pending.take() {
            let _ = rx.recv();
        }
    }
    pub fn open(&mut self, id: Option<u64>) {
        self.clear();
        self.selected = id;
        if self.pending.is_some() {
            self.reload = true;
        } else {
            self.start(Job::List);
        }
    }
    fn start(&mut self, job: Job) {
        if self.pending.is_some() {
            return;
        }
        self.error = None;
        let Some(service) = self.service.clone() else {
            return;
        };
        let (tx, rx) = sync_channel(1);
        if std::thread::Builder::new()
            .name("relay".into())
            .spawn(move || {
                let _ = tx.send(service(job));
            })
            .is_ok()
        {
            self.pending = Some(rx);
        } else {
            self.error = Some(Problem::Busy)
        }
    }
    fn poll(&mut self, ui: &Ui) {
        let Some(rx) = &self.pending else { return };
        let response = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(Problem::Storage),
        };
        self.pending = None;
        if std::mem::take(&mut self.reload) {
            self.start(Job::List);
            ui.ctx().request_repaint();
            return;
        }
        match response {
            Ok(Response::List(rows)) => {
                self.rows = rows;
                self.clear();
                if let Some(id) = self.selected.take()
                    && let Some(row) = self.rows.iter().find(|r| r.id == id)
                {
                    self.page = Page::Refresh(row.clone());
                }
            }
            Ok(Response::Preview(site, reading)) => {
                self.site = site;
                self.page = Page::Preview(reading);
            }
            Err(e) => {
                self.error = Some(e);
                if matches!(self.page, Page::Confirm | Page::Preview(_)) {
                    self.page = Page::Edit
                }
            }
        }
    }
    fn edit(&mut self, u: &mut Ui, en: bool) {
        let t = tr(en);
        group(u, |u| {
            field(u, t("站点名称", "Site name"), &mut self.site.alias, 286.);
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(t("接口类型", "API"));
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    picker("relay-type", 304., 214.)
                        .selected_text(self.site.kind.label(en))
                        .show_ui(u, |u| {
                            for kind in Kind::ALL {
                                if nav(u, kind.label(en), self.site.kind == kind, None) {
                                    if self.site.kind != kind {
                                        self.site.kind = kind;
                                        self.key.zeroize();
                                        self.error = None
                                    }
                                    u.close();
                                }
                            }
                        });
                });
            });
            let custom = self.site.kind == Kind::Custom;
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(if custom {
                    t("完整地址", "Endpoint")
                } else {
                    t("站点地址", "Site URL")
                });
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    let prompt = if custom {
                        "https://example.org/api/balance"
                    } else {
                        "https://example.org"
                    };
                    if u.add(
                        TextEdit::singleline(&mut self.site.endpoint)
                            .char_limit(512)
                            .hint_text(prompt)
                            .desired_width(286.)
                            .margin(Margin::symmetric(9, 5)),
                    )
                    .changed()
                    {
                        self.key.zeroize();
                        self.error = None;
                    }
                });
            });
            if custom {
                field(
                    u,
                    t("密钥请求头", "Key header"),
                    &mut self.site.header,
                    286.,
                );
                field(
                    u,
                    t("JSON 路径", "JSON path"),
                    &mut self.site.selector,
                    286.,
                );
                field(u, t("单位", "Unit"), &mut self.site.unit, 286.);
            }
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label("API Key");
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    let mut out = TextEdit::singleline(&mut *self.key)
                        .password(true)
                        .id_salt("relay-key")
                        .char_limit(2048)
                        .desired_width(286.)
                        .margin(Margin::symmetric(9, 5))
                        .show(u);
                    out.state.clear_undoer();
                });
            });
            if custom {
                hint(
                    u,
                    t(
                        "Bearer 自动加前缀。Authorization 或 X-API-Key 原样发送。数组可用 data.items.0.balance。",
                        "Bearer adds the prefix. Authorization or X-API-Key sends the raw key. Example path: data.items.0.balance.",
                    ),
                );
            } else {
                hint(
                    u,
                    t(
                        "请填写站点根地址。下一步会显示密钥的发送目标。",
                        "Enter the site origin. Review the destination before the test.",
                    ),
                );
            }
        });
        if self.error == Some(Problem::Unsupported)
            && self.site.kind != Kind::Custom
            && u.button(t("改用自定义映射", "Map manually")).clicked()
        {
            self.site.kind = Kind::Custom;
            self.error = None;
        }
    }
    fn list(&mut self, u: &mut Ui, en: bool) {
        let t = tr(en);
        if self.rows.is_empty() {
            group(u, |u| {
                u.label(t("添加一个余额来源", "Add a balance source"));
                hint(
                    u,
                    t(
                        "支持 New API、Sub2API、One API 和自定义 HTTPS GET。先预览，再保存。",
                        "New API, Sub2API, One API or a custom HTTPS GET. Preview before saving.",
                    ),
                );
            });
        }
        for row in &self.rows {
            group(u, |u| {
                u.horizontal(|u| {
                    u.set_height(ROW);
                    u.allocate_ui_with_layout(
                        vec2(250., ROW),
                        Layout::left_to_right(Align::Center),
                        |u| {
                            u.add(Label::new(RichText::new(&row.site.alias).size(16.)).truncate());
                        },
                    );
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        u.add(
                            Label::new(RichText::new(row.reading.display(en)).size(17.)).truncate(),
                        );
                    });
                });
                hint(
                    u,
                    format!("{}   ·   {}", row.site.kind.label(en), row.site.endpoint),
                );
                u.horizontal(|u| {
                    u.set_height(ROW);
                    u.label(
                        RichText::new(format!(
                            "{}  {}",
                            t("上次查询", "Last check"),
                            agentmochi_ui::time(row.sampled)
                        ))
                        .color(SUB)
                        .size(13.),
                    );
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        if u.button(t("刷新", "Refresh")).clicked() {
                            self.page = Page::Refresh(row.clone())
                        }
                        if u.button(t("移除", "Remove")).clicked() {
                            self.page = Page::Remove(row.clone())
                        }
                    });
                });
            });
        }
    }
    fn review(&self, u: &mut Ui, en: bool) {
        let t = tr(en);
        let site = match &self.page {
            Page::Refresh(r) | Page::Remove(r) => &r.site,
            _ => &self.site,
        };
        group(u, |u| {
            u.label(
                RichText::new(format!("{}   ·   {}", site.alias, site.kind.label(en))).size(16.),
            );
            u.add_space(6.);
            u.add(Label::new(&site.endpoint).wrap());
            if let Page::Remove(_) = &self.page {
                hint(
                    u,
                    t(
                        "将一并删除本机的密钥和上次读数。",
                        "The local key and last reading will also be removed.",
                    ),
                );
                return;
            }
            if site.kind == Kind::Custom {
                hint(
                    u,
                    format!(
                        "GET   ·   {}   ·   {}   ·   {}",
                        site.header, site.selector, site.unit
                    ),
                );
            } else {
                hint(u, paths(site.kind))
            }
            u.add_space(10.);
            if let Page::Preview(value) = &self.page {
                u.label(RichText::new(value.display(en)).size(22.));
                hint(
                    u,
                    match value.kind {
                        Kind::NewApi => t(
                            "此数值是令牌额度，按站点原始单位显示。",
                            "Token quota in the site's original units.",
                        ),
                        Kind::OneApi => t(
                            "已扣除用量，单位取决于站点配置。",
                            "Usage deducted. Units depend on the site's configuration.",
                        ),
                        _ => t(
                            "保存后可从用量面板查看。",
                            "The dashboard will show this reading once saved.",
                        ),
                    },
                );
                hint(
                    u,
                    t(
                        "密钥由 Windows 在本机加密保存。不会自动查询。",
                        "Windows encrypts this key locally. Refreshes stay manual.",
                    ),
                );
            } else {
                hint(
                    u,
                    t(
                        "仅向上述地址发送该站点的专用密钥。只读 GET，遇到重定向即停止。",
                        "Send the site's key only to this destination. GET only. Redirects are blocked.",
                    ),
                );
            }
        });
    }
    pub fn draw(&mut self, ui: &mut Ui, en: bool) -> Option<Command> {
        self.poll(ui);
        let t = tr(en);
        let busy = self.pending.is_some();
        let mut action = None;
        let mut job = None;
        body(ui, ("relays", std::mem::discriminant(&self.page)), |u| {
            u.add_enabled_ui(!busy, |u| match self.page {
                Page::Edit => self.edit(u, en),
                Page::List => self.list(u, en),
                _ => self.review(u, en),
            });
        });
        footer(ui, |u| {
            let label = match self.page {
                Page::List => t("添加站点", "Add site"),
                Page::Edit => t("核对地址", "Review"),
                Page::Confirm => t("授权并预览", "Authorize preview"),
                Page::Preview(_) => t("保存站点", "Save site"),
                Page::Refresh(_) => t("授权并刷新", "Authorize refresh"),
                Page::Remove(_) => t("确认移除", "Remove site"),
            };
            if u.add_enabled_ui(!busy, |u| primary(u, label).clicked())
                .inner
            {
                self.error = None;
                match &self.page {
                    Page::List => self.page = Page::Edit,
                    Page::Edit => {
                        self.site.alias = self.site.alias.trim().to_string();
                        self.site.endpoint = self.site.endpoint.trim().to_string();
                        if !agentmochi_core::accounts::validate_alias(&self.site.alias) {
                            self.error = Some(Problem::Name)
                        } else if self.key.is_empty() {
                            self.error = Some(Problem::Key)
                        } else {
                            self.page = Page::Confirm
                        }
                    }
                    Page::Confirm => {
                        job = Some(Job::Preview(
                            self.site.clone(),
                            std::mem::take(&mut self.key),
                        ))
                    }
                    Page::Preview(value) => job = Some(Job::Save(self.site.clone(), value.clone())),
                    Page::Refresh(r) => job = Some(Job::Refresh(r.clone())),
                    Page::Remove(r) => job = Some(Job::Remove(r.clone())),
                }
            }
            let cancel = if matches!(self.page, Page::List) {
                t("关闭", "Close")
            } else {
                t("取消", "Cancel")
            };
            if u.add_enabled(!busy, Button::new(cancel)).clicked() {
                match self.page {
                    Page::List => action = Some(Command::Close),
                    Page::Confirm => self.page = Page::Edit,
                    _ => self.clear(),
                }
            }
            if busy {
                hint(u, t("正在处理…", "Working…"))
            } else if let Some(problem) = self.error {
                hint(u, problem.label(en))
            }
        });
        if let Some(job) = job {
            self.start(job)
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relay_edit_review_and_results() {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.page = 6;
        let s = Site {
            alias: "Demo".into(),
            endpoint: "https://relay.example.org/balance".into(),
            kind: Kind::Custom,
            ..Site::default()
        };
        draft.relays.site = s.clone();
        let value = Reading {
            value: Some(42.into()),
            unit: "USD".into(),
            kind: Kind::Custom,
            unlimited: false,
        };
        draft.relays.rows.push(Record {
            site: s,
            id: 1,
            sampled: 1_800_000_000,
            reading: value.clone(),
        });
        let mut surface = agentmochi_ui::surface::Surface::default();
        for (i, page) in [Page::Edit, Page::Confirm, Page::Preview(value), Page::List]
            .into_iter()
            .enumerate()
        {
            draft.relays.page = page;
            for _ in 0..2 {
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(draft.draw(u).is_none())
                });
            }
            assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            save_settings_frame(&surface, &format!("relay-{i}"), 824, 574);
        }
    }
}
