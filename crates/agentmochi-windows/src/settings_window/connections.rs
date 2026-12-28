use super::*;
use crate::connections::{Connector, Job, Report, State};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Consent {
    Test,
    Monitor,
}

enum Destination {
    Account(u64),
    Provider(Provider),
}

fn connection_message(state: State, provider: Option<Provider>, en: bool) -> &'static str {
    let (zh, eng) = match (provider, state) {
        (Some(Provider::Codex), State::Auth | State::Unsupported) => (
            "请在 Codex 中使用 ChatGPT 登录后重试。",
            "Sign in to Codex with ChatGPT and retry.",
        ),
        (Some(Provider::Codex), State::InvalidPath) => (
            "请浏览并选择本机的 codex.exe。",
            "Browse to codex.exe on this PC.",
        ),
        (Some(Provider::Deepseek), State::Auth) => {
            ("请检查 DeepSeek API Key。", "Check your DeepSeek API key.")
        }
        (Some(Provider::Deepseek), State::NoReading) => (
            "DeepSeek 未返回可用总额，请稍后重试。",
            "No total balance from DeepSeek. Retry later.",
        ),
        (Some(Provider::Codex), State::NoReading) => (
            "未收到额度数据，请检查 Codex 登录和版本。",
            "No limits returned. Check Codex sign-in and version.",
        ),
        (Some(Provider::Deepseek), State::Success) => (
            "余额已刷新，可查看详情。",
            "Balance refreshed. Open View details to see it.",
        ),
        _ => return state.label(en),
    };
    if en { eng } else { zh }
}

#[derive(Default)]
pub(super) struct Form {
    pub service: Option<Connector>,
    pending: Option<Receiver<Result<Report, State>>>,
    report: Report,
    selected: Option<u64>,
    target: Option<Destination>,
    queued: Option<Destination>,
    path: String,
    manual_path: bool,
    confirm: Option<Consent>,
    detecting: bool,
}

impl Form {
    pub fn set_path(&mut self, path: String) {
        self.path = path;
        self.manual_path = !self.path.trim().is_empty();
        self.confirm = None;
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
        self.detecting = matches!(job, Job::Inspect);
        self.confirm = None;
        if self.detecting {
            // Never present the last account as the destination of a failed scan.
            self.report = Report::default();
        } else {
            self.report.state = State::Ready;
        }
        let Some(service) = self.service.clone() else {
            self.report.state = State::Failed;
            return;
        };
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
        self.request_inspection(Some(Destination::Provider(p)));
    }
    pub fn inspect(&mut self, id: Option<u64>) {
        self.request_inspection(id.map(Destination::Account));
    }
    fn request_inspection(&mut self, target: Option<Destination>) {
        if self.pending.is_some() {
            // The in-flight report may predate account creation. Finish it for
            // its original account and read the new list before selecting.
            if target.is_some() {
                self.queued = target;
            }
            return;
        }
        self.target = target;
        self.start(Job::Inspect)
    }
    fn select_after_inspection(&mut self) {
        let target = self.target.take();
        let explicit = target.is_some();
        let entries = &self.report.entries;
        let selected = match target {
            Some(Destination::Account(id)) => entries.iter().find(|e| e.account.id == id),
            Some(Destination::Provider(p)) => entries
                .iter()
                .find(|e| e.account.enabled && e.account.provider == p),
            None => entries
                .iter()
                .find(|e| Some(e.account.id) == self.selected)
                .or_else(|| entries.first()),
        };
        let id = selected.map(|e| e.account.id);
        if self.manual_path && id == self.selected && selected.is_some_and(|e| !e.monitoring) {
            // Re-scanning must not overwrite a path chosen with Browse.
            self.confirm = None;
            return;
        }
        self.choose(id);
        if explicit && id.is_none() {
            self.report.state = State::Changed;
        }
    }
    fn choose(&mut self, id: Option<u64>) {
        self.selected = id;
        self.manual_path = false;
        self.path = self
            .report
            .entries
            .iter()
            .find(|r| Some(r.account.id) == id)
            .and_then(|r| {
                // Never replace an approved path with a newly detected executable.
                if r.monitoring {
                    return r.runtime_path.clone();
                }
                self.report
                    .detected
                    .iter()
                    .find(|(p, _)| *p == r.account.provider)
                    .map(|(_, s)| s.clone())
            })
            .unwrap_or_default();
        self.confirm = None;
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
                                self.select_after_inspection();
                            } else if matches!(self.report.state, State::Enabled | State::Disabled)
                            {
                                let state = self.report.state;
                                self.choose(self.selected);
                                self.report.state = state;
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
                            State::Enabled if row.runtime_path.is_some() => sprites.connected(p),
                            State::Disabled
                            | State::RuntimeChanged
                            | State::Auth
                            | State::NoReading
                            | State::Network
                            | State::Timeout
                            | State::Changed
                            | State::Expired
                            | State::Waiting => sprites.invalidate(p),
                            _ => {}
                        }
                    }
                    if let Some(next) = self.queued.take() {
                        sprites.hide_offer();
                        self.request_inspection(Some(next));
                        ui.ctx().request_repaint();
                    }
                }
            }
        }
    }
    fn confirmed_job(&self, index: usize) -> Option<Job> {
        let row = self.report.entries.get(index)?;
        let account = &row.account;
        if !account.enabled || self.selected != Some(account.id) {
            return None;
        }
        if row.monitoring {
            // Refresh only the approved binding, never the editable test path.
            if self.confirm.is_some() || self.report.state == State::RuntimeChanged {
                return None;
            }
            let path = row.runtime_path.as_ref().filter(|p| !p.trim().is_empty())?;
            return Some(Job::RefreshRuntime(account.clone(), path.clone()));
        }
        let path = self.path.trim();
        if path.is_empty() {
            return None;
        }
        match self.confirm? {
            Consent::Test => Some(Job::Test(account.clone(), path.to_owned())),
            Consent::Monitor => Some(Job::EnableRuntime(
                account.clone(),
                self.report.interval,
                path.to_owned(),
            )),
        }
    }
    fn unconfigured_programs(&self) -> impl Iterator<Item = &(Provider, String)> {
        self.report
            .detected
            .iter()
            .filter(|(p, _)| !self.report.entries.iter().any(|e| e.account.provider == *p))
    }
    fn runtime_controls(
        &mut self,
        u: &mut Ui,
        en: bool,
        index: usize,
    ) -> (Option<Command>, Option<Job>) {
        let row = &self.report.entries[index];
        let a = &row.account;
        let tr = |zh, eng| if en { eng } else { zh };
        let codex = a.provider == Provider::Codex;
        let exe = if codex {
            "codex.exe"
        } else {
            "copilot-runtime.exe"
        };
        let seconds = self.report.interval;
        let changed = row.monitoring
            && (row
                .runtime_path
                .as_ref()
                .is_none_or(|p| p.trim().is_empty())
                || self.report.state == State::RuntimeChanged);
        let conflict =
            !row.monitoring
                && self.report.entries.iter().any(|e| {
                    e.monitoring && e.account.provider == a.provider && e.account.id != a.id
                });
        let mut action = None;
        let mut job = None;
        if !a.enabled {
            u.label(tr("账号已停用。", "Account disabled."));
        } else if changed {
            u.label(State::RuntimeChanged.label(en));
        } else {
            let name = if row.monitoring {
                tr("已授权的本机程序", "Approved executable")
            } else {
                tr(
                    "本机程序 · 请核对完整路径",
                    "Local executable · verify the full path",
                )
            };
            u.label(RichText::new(name).color(SUB));
            if row.monitoring {
                u.add(Label::new(row.runtime_path.as_deref().unwrap_or_default()).wrap());
            } else if self.confirm.is_some() {
                u.add(Label::new(self.path.trim()).wrap());
            } else {
                u.horizontal(|u| {
                    let width = (u.available_width() - 114.).max(80.);
                    if u.add(
                        TextEdit::singleline(&mut self.path)
                            .id_salt(("runtime-path", a.id))
                            .char_limit(1024)
                            .desired_width(width)
                            .hint_text(exe)
                            .margin(Margin::symmetric(9, 5)),
                    )
                    .changed()
                    {
                        self.manual_path = !self.path.trim().is_empty();
                        self.report.state = State::Ready;
                    }
                    if u.button(tr("浏览…", "Browse…")).clicked() {
                        action = Some(Command::Browse(a.provider));
                    }
                });
                if self.path.trim().is_empty() {
                    let hint = if en {
                        format!("Sign in first, then use Browse… to select {exe} on this PC.")
                    } else {
                        format!("请先在原应用中登录，再点「浏览…」选择本机的 {exe}。")
                    };
                    u.add(Label::new(RichText::new(hint).color(SUB).size(13.)).wrap());
                }
            }
            u.add_space(4.);
            let help = if self.confirm == Some(Consent::Test) {
                if codex {
                    tr(
                        "本次查询仅在内存中保留读数，监控设置不变。",
                        "This check stays in memory. Monitoring settings stay unchanged.",
                    )
                } else {
                    tr(
                        "本次查询保存用量快照，监控设置不变。",
                        "This check saves a usage snapshot. Monitoring settings stay unchanged.",
                    )
                }
                .to_owned()
            } else if conflict {
                State::RuntimeConflict.label(en).to_owned()
            } else if row.monitoring {
                if en {
                    format!(
                        "Monitoring every {seconds}s. Stop before switching sign-ins, then authorize again."
                    )
                } else {
                    format!(
                        "后台监控已开启，每 {seconds} 秒刷新。切换登录前请关闭监控，再重新授权。"
                    )
                }
            } else if self.confirm == Some(Consent::Monitor) {
                if en {
                    format!(
                        "Check now, then run {exe} every {seconds}s for this sign-in. Save the path, account binding and usage history on this PC. Stop before switching sign-ins, then authorize again."
                    )
                } else {
                    format!(
                        "立即核对登录和额度，之后每 {seconds} 秒运行 {exe} 查询。本机保存程序路径、账号绑定和用量历史。切换登录前请关闭监控，再重新授权。"
                    )
                }
            } else if en {
                format!(
                    "Monitoring is off. Check quota once or allow automatic checks every {seconds}s."
                )
            } else {
                format!("监控未开启。可手动查询一次额度，或授权每 {seconds} 秒自动查询。")
            };
            u.add(Label::new(RichText::new(help).size(13.).color(SUB)).wrap());
        }
        if let Some(consent) = self.confirm {
            u.add(
                Label::new(format!(
                    "{}  {}   #{}",
                    tr("确认当前登录属于", "Verify current sign-in for"),
                    a.alias,
                    a.id
                ))
                .wrap(),
            );
            u.horizontal(|u| {
                let label = match consent {
                    Consent::Monitor => tr("确认并开启监控", "Confirm monitoring"),
                    Consent::Test => tr("确认并查询一次", "Confirm and run once"),
                };
                if primary(u, label).clicked() {
                    job = self.confirmed_job(index);
                }
                if u.button(tr("取消", "Cancel")).clicked() {
                    self.confirm = None;
                }
            });
        } else {
            let mut refresh = false;
            u.horizontal(|u| {
                let ready = !self.path.trim().is_empty();
                if row.monitoring {
                    if a.enabled && !changed && primary(u, tr("立即刷新", "Refresh now")).clicked()
                    {
                        refresh = true;
                    }
                    if u.button(tr("关闭监控", "Stop monitoring")).clicked() {
                        job = Some(Job::Disable(a.clone()));
                    }
                } else if a.enabled
                    && !conflict
                    && u.add_enabled_ui(ready, |u| {
                        primary(u, tr("开启后台监控", "Enable monitoring"))
                    })
                    .inner
                    .clicked()
                {
                    self.confirm = Some(Consent::Monitor);
                    self.report.state = State::Ready;
                }
                if a.enabled && !changed {
                    if !row.monitoring
                        && u.add_enabled(ready, Button::new(tr("手动查询", "Check once")))
                            .clicked()
                    {
                        self.confirm = Some(Consent::Test);
                        self.report.state = State::Ready;
                    }
                    if u.button(tr("查看详情", "View details")).clicked() {
                        action = Some(Command::Details(a.id));
                    }
                }
            });
            if refresh {
                job = self.confirmed_job(index);
            }
        }
        (action, job)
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
            if busy && (self.detecting || self.queued.is_some()) {
                u.label(tr(
                    "正在读取本机账号和程序…",
                    "Checking local accounts and programs…",
                ));
                return;
            }
            u.add_enabled_ui(!busy, |u| {
                if let Some(i) = index {
                    let row = self.report.entries[i].clone();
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
                                picker("connection-account", 320., 280.).selected_text(name(&row)).show_ui(u, |u| {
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
                        if runtime {
                            (action, job) = self.runtime_controls(u, en, i);
                        } else if !a.enabled {
                            u.label(tr("账号已停用，请先启用。", "This account is disabled."));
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
                            let info = if p == Provider::Deepseek {
                                tr("使用本机保存的 API Key 查询余额。单次查询不会改变监控设置。", "Check your balance using the saved API key. A one-time check leaves monitoring unchanged.")
                            } else {
                                tr("使用本机保存的密钥，只读查询以下地址。", "Use the saved key for a read-only request to")
                            };
                            u.add(Label::new(info).wrap());
                            u.label(RichText::new(target).size(13.).color(SUB));
                        } else {
                            u.label(State::Unsupported.label(en));
                        }
                        if !runtime && supported && a.enabled {
                            u.horizontal(|u| {
                                let test = if p == Provider::Deepseek {
                                    tr("授权查询一次", "Allow one check")
                                } else {
                                    tr("授权并测试", "Authorize test")
                                };
                                if primary(u, test).clicked() {
                                    job = Some(Job::Test(a.clone(), String::new()))
                                }
                                if u.button(tr("查看详情", "View details")).clicked() {
                                    action = Some(Command::Details(a.id))
                                }
                            });
                        }
                    });
                    if a.enabled {sprites.inline_row(u,p,en);}
                    if !runtime && (row.monitoring || (a.enabled && supported)) {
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
                            } else if p == Provider::Deepseek {
                                tr("使用保存的 API Key 查询余额", "check the balance with the saved API key")
                            } else {
                                tr("使用本机密钥联网查询", "query with the stored key")
                            };
                            let text = if row.monitoring {
                                if en {
                                    format!("On. Every {seconds}s, {kind} until revoked.")
                                } else {
                                    format!("已开启，每 {seconds} 秒{kind}，直至撤销。")
                                }
                            } else if en {
                                format!("Off. If enabled, {kind} every {seconds}s until revoked.")
                            } else {
                                format!("未开启。授权后每 {seconds} 秒{kind}，直至撤销。")
                            };
                            u.label(RichText::new(text).size(13.).color(SUB));
                        });
                    }
                } else if !busy {
                    if self.report.state != State::Ready {
                        group(u, |u| {
                            u.label(tr("未能读取目标账号，请重新检测。", "Could not load the requested account. Detect again."));
                        });
                        return;
                    }
                    group(u, |u| {
                        let detected = !self.report.detected.is_empty();
                        let add = if detected {
                            tr("添加其他服务", "Add another service")
                        } else {
                            tr("添加账号", "Add account")
                        };
                        u.label(tr("请先添加账号。Codex 可手动选择程序，DeepSeek 使用 API Key。", "Add an account first. You can select Codex manually or use a DeepSeek API key."));
                        if primary(u, add).clicked() {
                            action = Some(Command::Add(Provider::Deepseek))
                        }
                    });
                }
                let mut programs = self.unconfigured_programs().peekable();
                if programs.peek().is_some() {
                    group(u, |u| {
                        u.label(RichText::new(tr("已检测到本机程序，尚未检查登录状态。", "Programs found on this PC. Sign-in has not been checked.")).color(SUB).size(13.));
                        for (provider, path) in programs {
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
            let provider = index.map(|i| self.report.entries[i].account.provider);
            let msg = if busy {
                tr("正在处理…", "Working…")
            } else {
                connection_message(self.report.state, provider, en)
            };
            u.add(Label::new(RichText::new(msg).color(SUB).size(13.)).wrap());
        });
        if let Some(id) = picked {
            sprites.hide_offer();
            self.choose(Some(id))
        } else if let Some(job) = job {
            sprites.hide_offer();
            self.start(job);
            ui.ctx().request_repaint();
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::Entry;
    use agentmochi_core::model::Account;
    fn runtime(provider: Provider) -> Form {
        let mut form = Form::default();
        form.report.interval = 180;
        let path = if provider == Provider::Codex {
            r"C:\Local\codex.exe"
        } else {
            r"C:\Local\copilot-runtime.exe"
        };
        form.report.detected.push((provider, path.to_owned()));
        form.report.entries.push(Entry {
            account: Account {
                id: 1,
                alias: "Work".into(),
                provider,
                enabled: true,
            },
            target: None,
            bridge: None,
            monitoring: false,
            runtime_path: None,
        });
        form.choose(Some(1));
        form
    }

    #[test]
    fn codex_api_key_sign_in_gets_a_specific_recovery_message() {
        for en in [false, true] {
            assert!(
                connection_message(State::Unsupported, Some(Provider::Codex), en)
                    .contains("ChatGPT")
            );
            assert!(
                connection_message(State::Auth, Some(Provider::Deepseek), en).contains("DeepSeek")
            );
            assert_eq!(
                connection_message(State::Unsupported, Some(Provider::Cursor), en),
                State::Unsupported.label(en)
            );
        }
    }

    #[test]
    fn new_account_waits_for_an_older_job_then_inspects_without_authorizing() {
        let mut f = runtime(Provider::Codex);
        f.service = Some(std::sync::Arc::new(|job| {
            assert!(matches!(job, Job::Inspect));
            let mut report = runtime(Provider::Codex).report;
            let mut next = report.entries[0].clone();
            next.account.id = 42;
            next.account.provider = Provider::Deepseek;
            report.entries.push(next);
            Ok(report)
        }));
        let (tx, rx) = sync_channel(1);
        f.pending = Some(rx);
        f.inspect(Some(42));
        assert_eq!(f.selected, Some(1));
        tx.send(Ok(runtime(Provider::Codex).report)).unwrap();
        let mut surface = agentmochi_ui::surface::Surface::default();
        let mut sprites = sprites::Form::default();
        let start = std::time::Instant::now();
        while f.pending.is_some() {
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            surface.frame(824, 574, 1., |ui| f.poll(ui, &mut sprites));
        }
        assert_eq!(f.selected, Some(42));
        assert!(f.confirm.is_none() && f.path.is_empty());
        assert_eq!(f.report.state, State::Ready);
    }

    #[test]
    fn missing_destination_does_not_select_a_different_account() {
        for target in [
            Destination::Account(42),
            Destination::Provider(Provider::Deepseek),
        ] {
            let mut f = runtime(Provider::Codex);
            f.target = Some(target);
            f.confirm = Some(Consent::Monitor);
            f.select_after_inspection();
            assert_eq!(f.selected, None);
            assert_eq!(f.report.state, State::Changed);
            assert!(f.confirm.is_none() && f.path.is_empty());
        }
    }

    #[test]
    fn detection_only_offers_unconfigured_programs_and_respects_browse() {
        let mut f = runtime(Provider::Codex);
        assert_eq!(f.unconfigured_programs().count(), 0);
        f.report
            .detected
            .push((Provider::GithubCopilot, "other".into()));
        assert_eq!(
            f.unconfigured_programs().next().unwrap().0,
            Provider::GithubCopilot
        );
        f.report.detected.clear();
        f.choose(Some(1));
        assert!(f.path.is_empty());
        f.confirm = Some(Consent::Monitor);
        assert!(f.confirmed_job(0).is_none());
        let manual = r"C:\Selected\codex.exe";
        f.set_path(manual.into());
        f.report
            .detected
            .push((Provider::Codex, r"C:\Auto\codex.exe".into()));
        f.select_after_inspection();
        assert_eq!(f.path, manual);
        assert!(f.confirmed_job(0).is_none());
        f.report.entries[0].monitoring = true;
        f.report.entries[0].runtime_path = Some(r"C:\Approved\codex.exe".into());
        f.select_after_inspection();
        assert_eq!(f.path, r"C:\Approved\codex.exe");
    }

    #[test]
    fn testing_never_implies_monitoring_and_approval_resets_on_edits() {
        for provider in [Provider::Codex, Provider::GithubCopilot] {
            let mut f = runtime(provider);
            assert!(f.confirmed_job(0).is_none());
            f.confirm = Some(Consent::Test);
            assert!(
                matches!(f.confirmed_job(0), Some(Job::Test(a, p)) if a.provider == provider && p == f.path)
            );
            f.confirm = Some(Consent::Monitor);
            assert!(
                matches!(f.confirmed_job(0), Some(Job::EnableRuntime(a, 180, p)) if a.provider == provider && p == f.path)
            );
            f.set_path(String::new());
            assert!(f.confirm.is_none());
            f.confirm = Some(Consent::Monitor);
            assert!(f.confirmed_job(0).is_none());
            f.choose(Some(1));
            assert!(f.confirmed_job(0).is_none());
            let mut second = f.report.entries[0].clone();
            second.account.id = 2;
            f.report.entries.push(second);
            f.confirm = Some(Consent::Monitor);
            f.choose(Some(2));
            assert!(f.confirmed_job(1).is_none());
        }
    }

    #[test]
    fn monitoring_never_uses_a_discovered_path_instead_of_the_approved_one() {
        for (provider, explicit) in [
            (Provider::Codex, r"C:\Verified\codex.exe"),
            (Provider::GithubCopilot, r"C:\Verified\copilot-runtime.exe"),
        ] {
            let mut f = runtime(provider);
            f.report.entries[0].monitoring = true;
            f.report.entries[0].runtime_path = Some(explicit.to_owned());
            f.choose(Some(1));
            assert_eq!(f.path, explicit);
            f.path = f.report.detected[0].1.clone();
            assert!(f.confirm.is_none());
            assert!(
                matches!(f.confirmed_job(0), Some(Job::RefreshRuntime(a, p)) if a.id == 1 && a.provider == provider && p == explicit)
            );
            f.confirm = Some(Consent::Test);
            assert!(f.confirmed_job(0).is_none());
            f.confirm = None;
            f.report.state = State::RuntimeChanged;
            assert!(f.confirmed_job(0).is_none());
            f.report.state = State::Ready;
            f.report.entries[0].account.enabled = false;
            assert!(f.confirmed_job(0).is_none());
            f.report.entries[0].account.enabled = true;
            f.report.entries[0].monitoring = false;
            assert!(f.confirmed_job(0).is_none());
            f.report.entries[0].monitoring = true;
            f.report.entries[0].runtime_path = None;
            f.choose(Some(1));
            assert!(f.path.is_empty());
            assert!(f.confirmed_job(0).is_none());
        }
    }

    #[test]
    fn runtime_monitoring_screens() {
        for (service, en) in [(Provider::Codex, false), (Provider::GithubCopilot, true)] {
            let mut draft = Draft::new(
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
                "",
            );
            draft.page = 5;
            draft.connections = runtime(service);
            draft.form.language = if en { Language::EnUs } else { Language::ZhCn };
            let mut surface = agentmochi_ui::surface::Surface::default();
            for stage in ["off", "monitor", "test", "on", "changed", "missing"] {
                let f = &mut draft.connections;
                if stage == "missing" {
                    f.report.detected.clear();
                }
                let e = &mut f.report.entries[0];
                e.monitoring = matches!(stage, "on" | "changed");
                e.runtime_path = (stage == "on").then(|| f.path.clone());
                f.choose(Some(1));
                f.confirm = match stage {
                    "monitor" => Some(Consent::Monitor),
                    "test" => Some(Consent::Test),
                    _ => None,
                };
                for _ in 0..2 {
                    surface.frame(824, 574, 1., |u| {
                        background(u);
                        assert!(draft.draw(u).is_none());
                    });
                }
                let lang = if en { "en" } else { "zh" };
                save_settings_frame(&surface, &format!("runtime-{lang}-{stage}"), 824, 574);
            }
        }
    }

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
                runtime_path: None,
                bridge: (p == Provider::ClaudeCode).then(|| "{}".into()),
            });
        }
        let mut surface = agentmochi_ui::surface::Surface::default();
        for (i, language, label) in [
            (1, Language::ZhCn, "connection-1"),
            (2, Language::ZhCn, "connection-2"),
            (2, Language::EnUs, "connection-deepseek-en"),
            (3, Language::EnUs, "connection-3"),
        ] {
            draft.connections.choose(Some(i));
            assert_eq!(draft.connections.path.is_empty(), i != 1);
            draft.connections.confirm = (i == 1).then_some(Consent::Monitor);
            draft.form.language = language;
            for _ in 0..2 {
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(draft.draw(u).is_none())
                });
            }
            assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            save_settings_frame(&surface, label, 824, 574);
        }
    }
}
