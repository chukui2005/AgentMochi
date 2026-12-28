use super::*;
use crate::connections::{Connector, Job, Report, State};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

#[derive(Default)]
pub(super) struct Form {
    pub service: Option<Connector>,
    pending: Option<Receiver<Result<Report, State>>>,
    report: Report,
    selected: Option<u64>,
    target: Option<Provider>,
    path: String,
    confirm: bool,
    detecting: bool,
}

impl Form {
    pub fn set_path(&mut self, path: String) {
        self.path = path;
        self.confirm = false;
        self.report.state = State::Ready;
    }
    pub fn finish(&mut self) {
        if let Some(rx) = self.pending.take() {
            let _ = rx.recv();
        }
    }
    fn start(&mut self, job: Job) {
        if self.pending.is_some() {
            return;
        }
        let Some(service) = self.service.clone() else {
            return;
        };
        self.detecting = matches!(job, Job::Inspect);
        self.confirm = false;
        self.report.state = State::Ready;
        let (tx, rx) = sync_channel(1);
        if std::thread::Builder::new()
            .name("account-connection".into())
            .spawn(move || {
                let _ = tx.send(service(job));
            })
            .is_ok()
        {
            self.pending = Some(rx);
        } else {
            self.report.state = State::Failed
        }
    }
    pub fn for_provider(&mut self, p: Provider) {
        self.target = Some(p);
        self.inspect(None);
    }
    pub fn inspect(&mut self, id: Option<u64>) {
        if self.pending.is_some() {
            return;
        }
        self.selected = id.or(self.selected);
        self.start(Job::Inspect)
    }
    fn choose(&mut self, id: Option<u64>) {
        self.selected = id;
        self.path = self
            .report
            .entries
            .iter()
            .find(|r| Some(r.account.id) == id)
            .and_then(|r| {
                self.report
                    .detected
                    .iter()
                    .find(|(p, _)| *p == r.account.provider)
            })
            .map(|(_, s)| s.clone())
            .unwrap_or_default();
        self.confirm = false;
        self.report.state = State::Ready;
    }
    fn poll(&mut self, ui: &Ui, sprites: &mut sprites::Form) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ui
                    .ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100)),
                done => {
                    self.pending = None;
                    match done.unwrap_or(Err(State::Failed)) {
                        Err(e) => self.report.state = e,
                        Ok(mut r) => {
                            if !self.detecting {
                                r.detected = std::mem::take(&mut self.report.detected);
                            }
                            self.report = r;
                            if self.detecting {
                                let selected = self
                                    .target
                                    .take()
                                    .and_then(|p| {
                                        self.report
                                            .entries
                                            .iter()
                                            .find(|e| e.account.enabled && e.account.provider == p)
                                            .map(|e| e.account.id)
                                    })
                                    .or(self.selected)
                                    .filter(|id| {
                                        self.report.entries.iter().any(|e| e.account.id == *id)
                                    })
                                    .or_else(|| self.report.entries.first().map(|e| e.account.id));
                                self.choose(selected);
                            }
                        }
                    }
                    if !self.detecting
                        && let Some(row) = self
                            .report
                            .entries
                            .iter()
                            .find(|e| Some(e.account.id) == self.selected)
                    {
                        let p = row.account.provider;
                        match self.report.state {
                            State::Success if row.account.enabled => sprites.connected(p),
                            State::Disabled
                            | State::Auth
                            | State::Changed
                            | State::Expired
                            | State::Waiting => sprites.invalidate(p),
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, en: bool, sprites: &mut sprites::Form) -> Option<Command> {
        self.poll(ui, sprites);
        let tr = |zh, eng| if en { eng } else { zh };
        let busy = self.pending.is_some();
        let mut action = None;
        let mut job = None;
        let index = self
            .report
            .entries
            .iter()
            .position(|e| Some(e.account.id) == self.selected);
        let mut picked = None;
        body(ui, ("connections", self.selected), |u| {
            u.add_enabled_ui(!busy, |u| {
                if let Some(i) = index {
                    let row = &self.report.entries[i];
                    let a = &row.account;
                    let p = a.provider;
                    let runtime = matches!(p, Provider::Codex | Provider::GithubCopilot);
                    let supported = runtime || p == Provider::ClaudeCode || row.target.is_some();
                    let name = |e: &crate::connections::Entry| {
                        let alias: String = e.account.alias.chars().take(18).collect();
                        format!("{}   {}   #{}", service_name(e.account.provider), alias, e.account.id)
                    };
                    group(u, |u| {
                        u.horizontal(|u| {
                            u.set_height(ROW);
                            u.label(tr("账号", "Account"));
                            u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                picker("connection-account", 320., 280.).selected_text(name(row)).show_ui(u, |u| {
                                    for entry in &self.report.entries {
                                        let mark = agentmochi_core::summary::provider_mark(entry.account.provider);
                                        if nav(u, &name(entry), a.id == entry.account.id, Some(Symbol::Service(mark))) {
                                            picked = Some(entry.account.id);
                                            u.close();
                                        }
                                    }
                                });
                            });
                        });
                        if !a.enabled {
                            u.label(tr("账号已停用，请先启用。", "This account is disabled."));
                        } else if runtime {
                            let is_codex = p == Provider::Codex;
                            let exe = if is_codex { "codex.exe" } else { "copilot-runtime.exe" };
                            u.label(RichText::new(tr("本机程序 · 核对完整路径后再授权", "Local executable · verify the full path")).color(SUB));
                            if self.confirm {
                                u.add(Label::new(&self.path).wrap());
                            } else {
                                u.horizontal(|u| {
                                    let width = (u.available_width() - 114.).max(80.);
                                    if u.add(TextEdit::singleline(&mut self.path).char_limit(1024).desired_width(width).hint_text(exe).margin(Margin::symmetric(9, 5))).changed() {
                                        self.report.state = State::Ready;
                                    }
                                    if u.button(tr("浏览…", "Browse…")).clicked() {
                                        action = Some(Command::Browse(p));
                                    }
                                });
                            }
                            u.add_space(4.);
                            u.label(
                                RichText::new(if is_codex {
                                    tr("可重复手动查询，每次需确认。读数仅保存在内存中。", "Check again anytime. Confirm each check. Readings stay in memory.")
                                } else {
                                    tr("通过 Copilot SDK 读取当前额度，保存用量快照。", "Read quota via the Copilot SDK and save a usage snapshot.")
                                })
                                .size(13.)
                                .color(SUB),
                            );
                            if self.confirm {
                                u.label(format!("{}  {}   #{}", tr("确认当前登录属于", "Verify current sign-in for"), a.alias, a.id));
                            }
                        } else if p == Provider::ClaudeCode {
                            u.label(tr("仅读取 Claude Code 主动传入的额度。", "Read quota supplied by Claude Code only."));
                            if let Some(bridge) = &row.bridge {
                                u.label(
                                    RichText::new(tr(
                                        "将配置合并到 Claude Code 的 settings.json。保留已有的 statusLine。",
                                        "Merge into Claude Code settings.json. Preserve an existing statusLine.",
                                    ))
                                    .size(13.)
                                    .color(SUB),
                                );
                                if u.button(tr("复制桥接配置", "Copy bridge JSON")).clicked() {
                                    u.ctx().copy_text(bridge.clone())
                                }
                            }
                        } else if let Some(target) = &row.target {
                            u.label(tr("使用本机保存的密钥，只读查询以下地址。", "Use the saved key for a read-only request to"));
                            u.label(RichText::new(target).size(13.).color(SUB));
                        } else {
                            u.label(State::Unsupported.label(en));
                        }
                        if runtime && self.confirm {
                            u.horizontal(|u| {
                                if primary(u, tr("确认并查询一次", "Confirm and run once")).clicked() {
                                    job = Some(Job::Test(a.clone(), self.path.clone()))
                                }
                                if u.button(tr("取消", "Cancel")).clicked() {
                                    self.confirm = false
                                }
                            });
                        } else if supported && a.enabled {
                            u.horizontal(|u| {
                                u.add_enabled_ui(!runtime || !self.path.trim().is_empty(), |u| {
                                    if primary(u, tr("授权并测试", "Authorize test")).clicked() {
                                        if runtime { self.confirm = true } else { job = Some(Job::Test(a.clone(), String::new())) }
                                    }
                                });
                                if u.button(tr("查看详情", "View details")).clicked() {
                                    action = Some(Command::Details(a.id))
                                }
                            });
                        }
                    });
                    if a.enabled {sprites.inline_row(u,p,en);}
                    if row.monitoring || (a.enabled && supported && !runtime) {
                        group(u, |u| {
                            u.horizontal(|u| {
                                u.set_height(ROW);
                                u.label(tr("后台监控", "Background monitoring"));
                                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                    if row.monitoring {
                                        if u.button(tr("撤销授权", "Revoke")).clicked() {
                                            job = Some(Job::Disable(a.clone()))
                                        }
                                    } else if u.button(tr("授权并开启", "Allow monitoring")).clicked() {
                                        job = Some(Job::Enable(a.clone(), self.report.interval))
                                    }
                                });
                            });
                            let seconds = self.report.interval;
                            let kind = if p == Provider::ClaudeCode {
                                tr("读取本机样本", "read local samples")
                            } else {
                                tr("使用本机密钥联网查询", "query with the stored key")
                            };
                            let text = if en {
                                format!("Every {seconds}s, {kind} until revoked.")
                            } else {
                                format!("每 {seconds} 秒{kind}，直至撤销。")
                            };
                            u.label(RichText::new(text).size(13.).color(SUB));
                        });
                    }
                } else if !busy {
                    group(u, |u| {
                        u.label(tr("先添加一个本地账号，随后可单独授权。", "Add a local account before authorizing access."));
                        if primary(u, tr("添加账号", "Add account")).clicked() {
                            action = Some(Command::Add(Provider::Deepseek))
                        }
                    });
                }
                if !self.report.detected.is_empty() {
                    group(u, |u| {
                        u.label(RichText::new(tr("已识别的本机程序", "Detected executables")).color(SUB).size(13.));
                        for (provider, path) in &self.report.detected {
                            u.horizontal(|u| {
                                u.set_height(ROW);
                                u.label(service_name(*provider)).on_hover_text(path);
                                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                    if u.button(tr("添加账号", "Add account")).clicked() {
                                        action = Some(Command::Add(*provider))
                                    }
                                });
                            });
                        }
                    });
                }
            });
        });
        footer(ui, |u| {
            if u.button(tr("关闭", "Close")).clicked() {
                action = Some(Command::Close)
            }
            if u.add_enabled(!busy, Button::new(tr("重新检测", "Detect again")))
                .clicked()
            {
                job = Some(Job::Inspect)
            }
            let msg = if busy {
                tr("正在处理…", "Working…")
            } else {
                self.report.state.label(en)
            };
            u.add(Label::new(RichText::new(msg).color(SUB).size(13.)).wrap());
        });
        if let Some(id) = picked {
            sprites.hide_offer();
            self.choose(Some(id))
        } else if let Some(job) = job {
            sprites.hide_offer();
            self.start(job)
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::Entry;
    use agentmochi_core::model::Account;
    #[test]
    fn connection_form_screens() {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.page = 5;
        let form = &mut draft.connections;
        form.report.detected = vec![(Provider::Codex, r"C:\Program Files\Codex\codex.exe".into())];
        form.report.interval = 180;
        for (i, p) in [Provider::Codex, Provider::Deepseek, Provider::ClaudeCode]
            .into_iter()
            .enumerate()
        {
            form.report.entries.push(Entry {
                account: Account {
                    id: i as u64 + 1,
                    alias: "Work".into(),
                    provider: p,
                    enabled: true,
                },
                target: (p == Provider::Deepseek)
                    .then(|| "https://api.deepseek.com/user/balance".into()),
                monitoring: false,
                bridge: (p == Provider::ClaudeCode).then(|| "{}".into()),
            });
        }
        let mut surface = agentmochi_ui::surface::Surface::default();
        for i in 1..=3 {
            draft.connections.choose(Some(i));
            assert_eq!(draft.connections.path.is_empty(), i != 1);
            draft.connections.confirm = i == 1;
            draft.form.language = if i == 3 {
                Language::EnUs
            } else {
                Language::ZhCn
            };
            for _ in 0..2 {
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(draft.draw(u).is_none())
                });
            }
            assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            save_settings_frame(&surface, &format!("connection-{i}"), 824, 574);
        }
    }
}
