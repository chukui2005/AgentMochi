use super::*;
use crate::services::{Statistics, StatisticsBook, StatisticsJob as Job, StatisticsReply as Reply};
use agentmochi_core::{
    summary::DataState,
    usage::{Count, Issue, Report, Result as ReportResult, SiteUsage, Window as Daily},
};
use agentmochi_ui::egui::{Align2, FontId, Rect, Sense, pos2};
use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError, sync_channel},
};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
mod views;

const STATUS: [(Provider, &str); 5] = [
    (Provider::Codex, "https://status.openai.com/"),
    (Provider::ClaudeCode, "https://status.claude.com/"),
    (Provider::GithubCopilot, "https://www.githubstatus.com/"),
    (Provider::Deepseek, "https://status.deepseek.com/"),
    (Provider::Openrouter, "https://status.openrouter.ai/"),
];
// Shell receives only a constant URL on an explicit status-button click.
pub(super) fn open_status(hwnd: HWND, provider: Provider) -> bool {
    let Some((_, url)) = STATUS.iter().find(|(p, _)| *p == provider) else {
        return false;
    };
    let empty = std::ptr::null();
    unsafe {
        ShellExecuteW(
            hwnd,
            crate::wide("open").as_ptr(),
            crate::wide(url).as_ptr(),
            empty,
            empty,
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}
#[derive(Default, Clone, Copy, Eq, PartialEq)]
enum Tab {
    #[default]
    Daily,
    Relay,
    Status,
}
#[derive(Default)]
pub(super) struct Form {
    pub service: Option<Statistics>,
    pub link_error: bool,
    pending: Option<Receiver<ReportResult<Reply>>>,
    error: Option<Issue>,
    book: StatisticsBook,
    tab: Tab,
    preview: Option<Report>,
    deleting: bool,
    month: bool,
    chart: Option<Daily>,
    confirm: Option<u64>,
    queried: Option<(u64, SiteUsage)>,
}
fn muted(u: &mut Ui, label: impl Into<String>) {
    u.add(Label::new(RichText::new(label.into()).size(13.).color(SUB)).wrap());
}
impl Form {
    pub fn finish(&mut self) {
        if let Some(rx) = self.pending.take() {
            let _ = rx.recv();
        }
    }
    pub fn open(&mut self) {
        if self.pending.is_some() {
            return;
        }
        self.confirm = None;
        self.queried = None;
        self.deleting = false;
        self.preview = None;
        self.book = Default::default();
        self.chart = None;
        self.start(Job::Load);
    }
    pub fn preview(&mut self, path: PathBuf) {
        self.start(Job::Preview(path))
    }
    fn start(&mut self, job: Job) {
        if self.pending.is_some() {
            return;
        }
        let Some(service) = self.service.clone() else {
            return;
        };
        self.link_error = false;
        self.error = None;
        let (tx, rx) = sync_channel(1);
        if std::thread::Builder::new()
            .name("usage-on-demand".into())
            .spawn(move || {
                let _ = tx.send(service(job));
            })
            .is_ok()
        {
            self.pending = Some(rx);
        } else {
            self.error = Some(Issue::Storage)
        }
    }
    fn rebuild(&mut self) {
        let source = self.preview.as_ref().or(self.book.report.as_ref());
        self.chart = source.and_then(|r| r.window(if self.month { 30 } else { 7 }).ok());
    }
    fn poll(&mut self, u: &Ui) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => u
                    .ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80)),
                result => {
                    self.pending = None;
                    match result.unwrap_or(Err(Issue::Storage)) {
                        Ok(Reply::Loaded(book)) => {
                            self.book = book;
                            self.deleting = false;
                            self.preview = None;
                            self.rebuild();
                        }
                        Ok(Reply::Preview(r)) => {
                            self.deleting = false;
                            self.preview = Some(r);
                            self.rebuild();
                        }
                        Ok(Reply::Site(id, usage)) => {
                            self.queried = Some((id, usage));
                            self.confirm = None;
                        }
                        Err(e) => {
                            self.error = Some(e);
                            self.confirm = None;
                            self.deleting = false;
                        }
                    }
                }
            }
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, en: bool) -> Option<Command> {
        self.poll(ui);
        let busy = self.pending.is_some();
        let t = |zh, eng| if en { eng } else { zh };
        let mut action = None;
        let modal = self.preview.is_some() || self.deleting;
        body(ui, ("usage", self.tab as u8), |u| {
            u.add_enabled_ui(!busy, |u| {
                u.add_enabled_ui(!modal, |u| {
                    u.horizontal(|u| {
                        let prev = self.tab;
                        choice(u, &mut self.tab, Tab::Daily, t("日报", "Daily"));
                        choice(u, &mut self.tab, Tab::Relay, t("站点用量", "Relay usage"));
                        choice(u, &mut self.tab, Tab::Status, t("服务状态", "Status"));
                        if self.tab != prev {
                            self.error = None;
                            self.confirm = None;
                            self.link_error = false;
                        }
                    });
                });
                u.add_space(8.);
                match self.tab {
                    Tab::Daily => self.daily(u, en),
                    Tab::Relay => self.relays(u, en),
                    Tab::Status => action = self.status(u, en),
                }
            });
        });
        footer(ui, |u| {
            if self.deleting || self.preview.is_some() {
                let label = if self.deleting {
                    t("确认清除", "Clear")
                } else {
                    t("保存日报", "Save report")
                };
                if u.add_enabled_ui(!busy, |u| primary(u, label).clicked())
                    .inner
                {
                    self.start(Job::Replace {
                        old: self.book.report.clone(),
                        new: self.preview.clone(),
                    });
                }
                if u.add_enabled(!busy, Button::new(t("取消", "Cancel")))
                    .clicked()
                {
                    self.preview = None;
                    self.error = None;
                    self.deleting = false;
                    self.rebuild();
                }
            } else {
                let daily = self.tab == Tab::Daily;
                let label = if daily {
                    t("导入日报", "Import report")
                } else {
                    t("刷新列表", "Reload")
                };
                if u.add_enabled_ui(!busy, |u| primary(u, label).clicked())
                    .inner
                {
                    if daily {
                        action = Some(Command::ImportDaily);
                    } else {
                        self.open();
                    }
                }
                if u.button(t("关闭", "Close")).clicked() {
                    action = Some(Command::Close);
                }
            }
            let notice = if busy {
                t("正在读取…", "Loading…")
            } else if self.link_error {
                t("无法打开浏览器。", "Cannot open browser.")
            } else {
                self.error.map_or("", |e| e.label(en))
            };
            muted(u, notice);
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::{
        model::Account,
        relay::{Kind, Reading, Record, Site},
    };
    #[test]
    fn statistic_screens_at_desktop_size() {
        let mut d = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        d.page = 8;
        let mut surface = agentmochi_ui::surface::Surface::default();
        let rows:Vec<_>=[42,22,50,37,28,0,67,80,23,42,88,16,43,58,44,45,56,52,65,71,25,39,66,49,83,45,19,0,38,78].into_iter().enumerate().filter(|(i,_)|*i!=25).map(|(i,n)|serde_json::json!({
            "date":format!("2026-11-{:02}",i+1),"totalTokens":n*1000,"inputTokens":n*700,"outputTokens":n*300
        })).collect();
        let report =
            Report::parse(&serde_json::to_vec(&serde_json::json!({"daily":rows})).unwrap())
                .unwrap();
        d.statistics.book.accounts = vec![
            (
                Account {
                    id: 1,
                    provider: Provider::Deepseek,
                    alias: "Work".into(),
                    enabled: true,
                },
                DataState::Ok,
            ),
            (
                Account {
                    id: 2,
                    provider: Provider::ClaudeCode,
                    alias: "Example".into(),
                    enabled: true,
                },
                DataState::Stale,
            ),
        ];
        d.statistics.book.sources.push(Record {
            id: 1,
            site: Site {
                alias: "Work".into(),
                endpoint: "https://relay.example.org".into(),
                ..Site::default()
            },
            reading: Reading {
                kind: Kind::Sub2Api,
                unit: "USD".into(),
                unlimited: false,
                value: Some(10.into()),
            },
            sampled: 1,
        });
        d.statistics.queried = Some((
            1,
            SiteUsage {
                today: Some(Count {
                    total_tokens: 25000,
                    input_tokens: Some(15000),
                    output_tokens: Some(10000),
                }),
                total: Some(Count {
                    total_tokens: 90230,
                    input_tokens: None,
                    output_tokens: None,
                }),
            },
        ));
        for (name, tab) in [
            ("usage-empty", Tab::Daily),
            ("statistics", Tab::Daily),
            ("usage-month", Tab::Daily),
            ("metrics", Tab::Status),
            ("usage-site", Tab::Relay),
        ] {
            if name != "usage-empty" {
                d.statistics.book.report = Some(report.clone());
            }
            d.statistics.tab = tab;
            d.statistics.month = name == "usage-month";
            d.form.language = if d.statistics.month {
                Language::EnUs
            } else {
                Language::ZhCn
            };
            d.statistics.rebuild();
            for _ in 0..2 {
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(d.draw(u).is_none());
                });
            }
            assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            save_settings_frame(&surface, name, 824, 574);
        }
    }
}
