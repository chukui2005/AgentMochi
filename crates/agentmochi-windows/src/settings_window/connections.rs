use super::onboarding::access_note;
use super::*;
use crate::connections::{ApprovedRuntime, Connector, Job, Report, RuntimeSource, State};
use agentmochi_core::model::Account;
use agentmochi_ui::egui::Key;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Consent {
    Test,
    Monitor,
}

enum Destination {
    Account(u64),
    Provider(Provider),
}

fn program_path(ui: &mut Ui, path: &str) {
    let font = agentmochi_ui::egui::TextStyle::Body.resolve(ui.style());
    let line = ui
        .painter()
        .layout_no_wrap(path.into(), font, ui.visuals().text_color());
    // Prefer a directory boundary over a space in "Program Files" or a lone ".exe".
    if line.size().x > ui.available_width()
        && let Some((at, _)) = path
            .match_indices(['\\', '/'])
            .min_by_key(|(i, _)| i.abs_diff(path.len() / 2))
    {
        let (dir, file) = path.split_at(at + 1);
        ui.add(Label::new(format!("{dir}\n{file}")).wrap());
    } else {
        ui.add(Label::new(line));
    }
}

fn connection_message(state: State, provider: Option<Provider>, en: bool) -> &'static str {
    let (zh, eng) = match (provider, state) {
        (Some(Provider::Kimi), State::Auth) => {
            ("请使用 Kimi 国内站 API Key。", "Use a Kimi China API key.")
        }
        (Some(Provider::Glm), State::Auth | State::Forbidden | State::Rejected) => (
            "请检查智谱个人 Coding Plan 和密钥权限。",
            "Check your GLM plan and key permissions.",
        ),
        (Some(Provider::Openrouter), State::Auth) => (
            "请检查当前 OpenRouter API Key。",
            "Check this OpenRouter API key.",
        ),
        (Some(Provider::GithubCopilot), State::InvalidPath) => (
            "请选择本机的 copilot-runtime.exe。",
            "Select copilot-runtime.exe on this PC.",
        ),
        (Some(Provider::GithubCopilot), State::Auth) => (
            "请登录 GitHub Copilot 后重试。",
            "Sign in to GitHub Copilot and retry.",
        ),
        (Some(Provider::GithubCopilot), State::NoReading) => (
            "请检查 Copilot 套餐和运行时版本。",
            "Check the Copilot plan and runtime version.",
        ),
        (Some(Provider::Codex | Provider::GithubCopilot), State::Waiting) => (
            "程序暂不可用，监控会自动重试。",
            "Program unavailable. Monitoring will retry automatically.",
        ),
        (Some(Provider::ClaudeCode), State::Expired | State::Waiting) => (
            "请检查 Claude Code 状态栏配置，等待新样本。",
            "Check the Claude Code status line and wait for a new sample.",
        ),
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

fn oauth_note(
    u: &mut Ui,
    en: bool,
    form: &Form,
    row: &crate::connections::Entry,
    changed: bool,
    conflict: bool,
) {
    let tr = |zh, eng| if en { eng } else { zh };
    let seconds = form.report.interval;
    let monitoring = row.monitoring;
    if form.confirm.is_some() || monitoring {
        u.horizontal(|u| {
            u.set_height(ROW);
            u.label(tr("连接方式", "Connection"));
            u.with_layout(Layout::right_to_left(Align::Center), |u| {
                u.label("OAuth");
            });
        });
    }
    let text = if changed {
        tr("监控已暂停。请在 Codex 更新登录并核对工作区，关闭监控后重新授权或改用本机程序。", "Monitoring paused. Sign in again in Codex and check your workspace. Stop monitoring, then reauthorize or choose Local app.").to_owned()
    } else if conflict && form.confirm.is_none() {
        tr(
            "另一个 Codex 账号正在监控。仍可确认当前登录后查询一次。",
            "Another Codex account is monitored. You can still verify this sign-in and check once.",
        )
        .to_owned()
    } else if monitoring && row.runtime.as_ref().is_some_and(|r| r.retrying) {
        tr("上次未读到额度，将自动重试。请在 Codex 中检查登录，或关闭监控后改用本机程序。",
            "No reading. Retrying automatically. Check your sign-in in Codex or stop monitoring and choose Local app.").to_owned()
    } else if monitoring {
        if en {
            format!(
                "Checks every {seconds}s. Stop monitoring before changing accounts or connection methods."
            )
        } else {
            format!("每 {seconds} 秒自动刷新。切换账号或连接方式前，请先关闭监控。")
        }
    } else if let Some(confirm) = form.confirm {
        u.add(Label::new(tr(
            "只读 Codex 的 auth.json，向 chatgpt.com 发送访问令牌和工作区 ID 查询用量。",
            "Reads Codex auth.json and sends the access token and workspace ID to chatgpt.com for usage."
        )).wrap());
        match confirm {
            Consent::Test => tr(
                "仅查询一次，读数保留在内存中。",
                "Checks once. The result stays in memory.",
            )
            .to_owned(),
            Consent::Monitor if en => format!(
                "Check now and every {seconds}s. Save the account link and usage history locally. No tokens are saved."
            ),
            Consent::Monitor => format!(
                "立即查询，之后每 {seconds} 秒刷新。本机保存账号绑定和用量历史，不保存令牌。"
            ),
        }
    } else {
        u.add(
            Label::new(tr(
                "使用 Codex 已有的 ChatGPT 登录，无需启动程序。",
                "Use your existing ChatGPT sign-in without launching Codex.",
            ))
            .wrap(),
        );
        tr(
            "需要本机 auth.json 文件。若登录保存在系统凭据库，请选「本机程序」。",
            "Requires a local auth.json file. For keyring sign-ins, choose Local app.",
        )
        .to_owned()
    };
    u.add(Label::new(RichText::new(text).size(13.).color(SUB)).wrap());
    u.add_space(5.);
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
    oauth: bool,
    confirm: Option<Consent>,
    detecting: bool,
    replacement: Option<Zeroizing<String>>,
}

impl Form {
    pub fn clear_key(&mut self) {
        self.replacement = None;
    }

    pub fn set_path(&mut self, path: String) {
        self.oauth = false;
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
        self.clear_key();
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
        if (self.manual_path || self.oauth)
            && id == self.selected
            && selected.is_some_and(|e| !e.monitoring)
        {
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
        self.clear_key();
        self.selected = id;
        self.manual_path = false;
        self.oauth = false;
        self.path = self
            .report
            .entries
            .iter()
            .find(|r| Some(r.account.id) == id)
            .and_then(|r| {
                // Never replace an approved path with a newly detected executable.
                if r.monitoring {
                    match &r.runtime.as_ref()?.source {
                        RuntimeSource::Program(path) => return Some(path.clone()),
                        RuntimeSource::CodexOAuth => {
                            self.oauth = true;
                            return None;
                        }
                    }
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
                            State::Enabled if row.runtime.is_some() => sprites.connected(p),
                            State::Ready | State::Enabled => {}
                            _ => sprites.invalidate(p),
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
    fn uses_oauth(&self, index: usize) -> bool {
        let row = &self.report.entries[index];
        row.account.provider == Provider::Codex
            && if row.monitoring {
                row.runtime
                    .as_ref()
                    .is_some_and(|r| r.source == RuntimeSource::CodexOAuth)
            } else {
                self.oauth
            }
    }

    fn refreshable_runtime(&self, index: usize) -> Option<&ApprovedRuntime> {
        let row = self.report.entries.get(index)?;
        if !row.monitoring || row.paused || self.report.state == State::RuntimeChanged {
            return None;
        }
        row.runtime.as_ref().filter(|r| {
            r.generation != 0
                && match &r.source {
                    RuntimeSource::Program(path) => !path.trim().is_empty(),
                    RuntimeSource::CodexOAuth => row.account.provider == Provider::Codex,
                }
        })
    }

    fn confirmed_job(&self, index: usize) -> Option<Job> {
        let row = self.report.entries.get(index)?;
        let account = &row.account;
        if !account.enabled || self.selected != Some(account.id) {
            return None;
        }
        if row.monitoring {
            // A Store update changes the executable, but not the grant.
            if self.confirm.is_some() {
                return None;
            }
            let grant = self.refreshable_runtime(index)?;
            return Some(Job::RefreshRuntime(account.clone(), grant.generation));
        }
        let consent = self.confirm?;
        let source = match (self.oauth, self.path.trim()) {
            (true, _) if account.provider == Provider::Codex => RuntimeSource::CodexOAuth,
            (true, _) | (false, "") => return None,
            (false, path) => RuntimeSource::Program(path.to_owned()),
        };
        Some(match (consent, source) {
            (Consent::Test, RuntimeSource::CodexOAuth) => Job::TestCodexOAuth(account.clone()),
            (Consent::Test, RuntimeSource::Program(path)) => Job::Test(account.clone(), path),
            (Consent::Monitor, source) => {
                Job::EnableRuntime(account.clone(), self.report.interval, source)
            }
        })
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
        let conflict =
            !row.monitoring
                && self.report.entries.iter().any(|e| {
                    e.monitoring && e.account.provider == a.provider && e.account.id != a.id
                });
        let mut action = None;
        let mut job = None;
        if codex && a.enabled && !row.monitoring && self.confirm.is_none() {
            let previous = self.oauth;
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(tr("连接方式", "Connection"));
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    choice(u, &mut self.oauth, true, "OAuth");
                    choice(u, &mut self.oauth, false, tr("本机程序", "Local app"));
                });
            });
            if self.oauth != previous {
                self.report.state = State::Ready;
            }
        }
        let runtime = self.refreshable_runtime(index);
        let changed = row.monitoring && runtime.is_none();
        let oauth = self.uses_oauth(index);
        if !a.enabled {
            u.label(tr("账号已停用。", "Account disabled."));
        } else if oauth {
            oauth_note(u, en, self, row, changed, conflict);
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
            if let Some(ApprovedRuntime {
                source: RuntimeSource::Program(path),
                ..
            }) = runtime
            {
                program_path(u, path);
            } else if self.confirm.is_some() {
                program_path(u, self.path.trim());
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
                let updates = if codex {
                    tr(
                        "Microsoft Store 版升级通过核验后，监控会自动继续。",
                        " Monitoring continues after verified Microsoft Store updates.",
                    )
                } else {
                    ""
                };
                if en {
                    format!(
                        "Check now and run {exe} every {seconds}s. This PC stores the path, account link and usage history. Stop before switching accounts.{updates}"
                    )
                } else {
                    format!(
                        "现在查询额度，之后每 {seconds} 秒运行 {exe} 刷新。本机保存路径、账号绑定和用量历史。切换账号前请关闭监控。{updates}"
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
                    "{} {}",
                    tr("确认当前登录属于", "Verify current sign-in for"),
                    account_label(
                        a,
                        self.report.entries.iter().map(|entry| &entry.account),
                        en
                    )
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
                let ready = oauth || !self.path.trim().is_empty();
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
    fn key_editor(&mut self, u: &mut Ui, a: &Account, en: bool) -> Option<Job> {
        let tr = |zh, eng| if en { eng } else { zh };
        let key = self.replacement.as_mut()?;
        u.add(Label::new(RichText::new(tr(
            "请输入同一账号的新密钥。保存会替换本机密钥，不会查询或开启监控。",
            "Use a new key for this account. Saving replaces the local key without querying or enabling monitoring."
        )).size(13.).color(SUB)).wrap());
        let mut save = false;
        let mut cancel = false;
        u.horizontal(|u| {
            u.set_height(ROW);
            let mut out = TextEdit::singleline(&mut **key)
                .id_salt(("replace-key", a.id))
                .password(true)
                .hint_text("API Key")
                .desired_width((u.available_width() - 190.).max(96.))
                .margin(Margin::symmetric(9, 5))
                .show(u);
            out.state.clear_undoer();
            let valid = agentmochi_core::accounts::valid_api_key(key.as_bytes());
            save = u
                .add_enabled_ui(valid, |u| primary(u, tr("保存密钥", "Save key")).clicked())
                .inner;
            cancel =
                u.button(tr("取消", "Cancel")).clicked() || u.input(|i| i.key_pressed(Key::Escape));
        });
        if !key.is_empty() && !agentmochi_core::accounts::valid_api_key(key.as_bytes()) {
            u.label(tr(
                "请使用不含空格的 ASCII 密钥，最长 16 KiB。",
                "Use a visible ASCII key without spaces, up to 16 KiB.",
            ));
        }
        if cancel {
            self.clear_key();
        } else if save {
            return self
                .replacement
                .take()
                .map(|key| Job::SaveKey(a.clone(), key));
        }
        None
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
                    let editing = self.replacement.is_some();
                    group(u, |u| {
                        u.horizontal(|u| {
                            let name = |e: &crate::connections::Entry| {
                                account_label(&e.account, self.report.entries.iter().map(|entry| &entry.account), en)
                            };
                            u.set_height(ROW);
                            u.label(tr("账号", "Account"));
                            u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                picker("connection-account", 320., 280.).truncate().selected_text(name(&row)).show_ui(u, |u| {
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
                            u.add(Label::new(access_note(p, en)).wrap());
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
                            u.add(Label::new(access_note(p, en)).wrap());
                            u.add(Label::new(RichText::new(target).size(13.).color(SUB)).wrap());
                            if editing {
                                job = self.key_editor(u, a, en);
                            }
                        } else {
                            u.add(Label::new(access_note(p, en)).wrap());
                            if u.button(tr("查看详情", "View details")).clicked() {
                                action = Some(Command::Details(a.id))
                            }
                        }
                        if !runtime && supported && a.enabled && !editing {
                            u.horizontal(|u| {
                                let test = if row.target.is_some() { tr("授权查询一次", "Allow one check") } else { tr("读取本地样本", "Read local sample") };
                                if primary(u, test).clicked() {
                                    job = Some(Job::Test(a.clone(), String::new()))
                                }
                                if row.target.is_some() && (!row.monitoring || row.paused)
                                    && u.button(tr("更新密钥", "Update key")).clicked() {
                                    self.replacement = Some(Zeroizing::new(String::new()));
                                    self.report.state = State::Ready;
                                }
                                if u.button(tr("查看详情", "View details")).clicked() {
                                    action = Some(Command::Details(a.id))
                                }
                            });
                        }
                    });
                    if editing { return; }
                    if a.enabled && supported && !row.paused {sprites.inline_row(u,p,en);}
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
                                        if row.paused && a.enabled && u.button(tr("重新授权", "Reauthorize")).clicked() {
                                            job = Some(Job::Enable(a.clone(), self.report.interval))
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
                            let text = if row.paused {
                                if en {
                                    format!("Paused. Reauthorize to check every {seconds}s. One check won’t resume monitoring.")
                                } else {
                                    format!("已暂停。重新授权后每 {seconds} 秒查询一次。单次查询不会恢复监控。")
                                }
                            } else if row.monitoring {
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
                            u.add(Label::new(RichText::new(text).size(13.).color(SUB)).wrap());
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
                        u.label(tr("请先添加账号。Codex 可选本机程序或 OAuth，DeepSeek 使用 API Key。", "Add an account first. Codex supports the local app or OAuth. DeepSeek uses an API key."));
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
            let oauth = index.is_some_and(|i| self.uses_oauth(i));
            let msg = match self.report.state {
                _ if busy => tr("正在处理…", "Working…"),
                State::Auth | State::Waiting if oauth => tr(
                    "请在 Codex 中更新登录，或改用本机程序。",
                    "Sign in again in Codex or use the local app.",
                ),
                State::RuntimeChanged if oauth => tr(
                    "OAuth 监控已暂停，请重新授权。",
                    "OAuth paused. Authorize again.",
                ),
                State::Failed if oauth => tr(
                    "未能读取用量，请稍后重试或改用本机程序。",
                    "Usage unavailable. Retry later or use the local app.",
                ),
                state => connection_message(state, provider, en),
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
    fn approved(path: &str) -> ApprovedRuntime {
        ApprovedRuntime {
            source: RuntimeSource::Program(path.to_owned()),
            generation: 42,
            retrying: false,
        }
    }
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
            paused: false,
            runtime: None,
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
        f.report.entries[0].runtime = Some(approved(r"C:\Approved\codex.exe"));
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
                matches!(f.confirmed_job(0), Some(Job::EnableRuntime(a, 180, RuntimeSource::Program(p))) if a.provider == provider && p == f.path)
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
            f.report.entries[0].runtime = Some(approved(explicit));
            f.choose(Some(1));
            assert_eq!(f.path, explicit);
            f.path = f.report.detected[0].1.clone();
            assert!(f.confirm.is_none());
            assert!(
                matches!(f.confirmed_job(0), Some(Job::RefreshRuntime(a, 42)) if a.id == 1 && a.provider == provider)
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
            f.report.entries[0].runtime = None;
            f.choose(Some(1));
            assert!(f.path.is_empty());
            assert!(f.confirmed_job(0).is_none());
        }
    }

    #[test]
    fn codex_oauth_needs_its_own_confirmation_and_ignores_detected_programs() {
        let mut f = runtime(Provider::Codex);
        assert!(!f.oauth);
        f.oauth = true;
        assert!(f.confirmed_job(0).is_none());
        f.confirm = Some(Consent::Test);
        assert!(matches!(f.confirmed_job(0), Some(Job::TestCodexOAuth(a)) if a.id == 1));
        f.path.clear();
        f.confirm = Some(Consent::Monitor);
        assert!(
            matches!(f.confirmed_job(0), Some(Job::EnableRuntime(a, 180, RuntimeSource::CodexOAuth)) if a.id == 1)
        );
        f.choose(Some(1));
        assert!(!f.oauth && f.confirmed_job(0).is_none());
        let e = &mut f.report.entries[0];
        e.monitoring = true;
        e.runtime = Some(ApprovedRuntime {
            source: RuntimeSource::CodexOAuth,
            generation: 9,
            retrying: false,
        });
        f.choose(Some(1));
        assert!(f.oauth && f.path.is_empty());
        f.oauth = false;
        assert!(
            f.uses_oauth(0),
            "the approved source owns the status message"
        );
        assert!(matches!(
            f.confirmed_job(0),
            Some(Job::RefreshRuntime(_, 9))
        ));
        f.report.entries[0].paused = true;
        assert!(f.confirmed_job(0).is_none());
        f.choose(None);
        assert!(!f.oauth && f.confirmed_job(0).is_none());
        let mut other = runtime(Provider::GithubCopilot);
        other.oauth = true;
        other.confirm = Some(Consent::Monitor);
        assert!(other.confirmed_job(0).is_none());
    }

    #[test]
    fn selecting_oauth_and_cancelling_never_dispatches_a_job() {
        use crate::settings_window::interaction::{click, frame, settle};
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.page = 5;
        draft.form.language = Language::ZhCn;
        draft.connections = runtime(Provider::Codex);
        // The worker cannot return its error until the pending frame is drawn.
        let (tx, rx) = sync_channel(0);
        draft.connections.service = Some(std::sync::Arc::new(move |job| {
            tx.send(job).unwrap();
            Err(State::Failed)
        }));
        let mut surface = agentmochi_ui::surface::Surface::default();
        frame(&mut draft, &mut surface, vec![]);
        click(&mut draft, &mut surface, 740., 164.);
        assert!(draft.connections.oauth);
        click(&mut draft, &mut surface, 280., 251.);
        assert!(draft.connections.confirm == Some(Consent::Monitor));
        click(&mut draft, &mut surface, 379., 275.);
        assert!(draft.connections.confirm.is_none());
        assert!(draft.connections.pending.is_none());
        assert!(rx.try_recv().is_err());
        click(&mut draft, &mut surface, 371., 251.);
        assert!(draft.connections.confirm == Some(Consent::Test));
        assert!(draft.connections.pending.is_none());
        assert!(rx.try_recv().is_err());
        click(&mut draft, &mut surface, 274., 275.);
        assert!(draft.connections.pending.is_some());
        let job = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(matches!(job, Job::TestCodexOAuth(a) if a.id == 1));
        settle(&mut draft, &mut surface, |d| {
            d.connections.pending.is_some()
        });
        assert_eq!(draft.connections.report.state, State::Failed);
        assert!(rx.try_recv().is_err());
        draft.connections.finish();
        assert_eq!(draft.connections.report.state, State::Failed);
    }

    #[test]
    fn closing_drains_the_connection_without_publishing_a_late_result() {
        let mut form = Form::default();
        let (tx, rx) = sync_channel(0);
        form.pending = Some(rx);
        let sender = std::thread::spawn(move || tx.send(Err(State::Failed)).unwrap());
        form.finish();
        sender.join().unwrap();
        assert!(form.pending.is_none());
        assert_eq!(form.report.state, State::Ready);
    }

    #[test]
    fn runtime_monitoring_screens() {
        for (service, en, name) in [
            (Provider::Codex, false, "zh"),
            (Provider::Codex, true, "codex-en"),
            (Provider::GithubCopilot, true, "en"),
        ] {
            let mut draft = Draft::new(
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
                "",
            );
            draft.page = 5;
            draft.connections = runtime(service);
            if service == Provider::Codex {
                draft.connections.report.detected[0].1 =
                    r"C:\Program Files\WindowsApps\OpenAI.Codex_1.10.0.0_x64__2p2nqsd0c76g0\app\resources\codex.exe".into();
            }
            draft.form.language = if en { Language::EnUs } else { Language::ZhCn };
            let mut surface = agentmochi_ui::surface::Surface::default();
            for stage in [
                "off",
                "monitor",
                "test",
                "on",
                "waiting",
                "changed",
                "oauth-off",
                "oauth-monitor",
                "oauth-test",
                "oauth-on",
                "oauth-waiting",
                "oauth-reopen",
                "oauth-changed",
                "oauth-login",
                "missing",
            ] {
                let oauth = stage.starts_with("oauth-");
                if oauth && service != Provider::Codex {
                    continue;
                }
                let phase = stage.strip_prefix("oauth-").unwrap_or(stage);
                let f = &mut draft.connections;
                if stage == "missing" {
                    f.report.detected.clear();
                }
                let e = &mut f.report.entries[0];
                e.monitoring = matches!(phase, "on" | "waiting" | "reopen" | "changed");
                e.paused = phase == "changed";
                e.runtime = if oauth && e.monitoring {
                    Some(ApprovedRuntime {
                        source: RuntimeSource::CodexOAuth,
                        generation: 42,
                        retrying: matches!(phase, "waiting" | "reopen"),
                    })
                } else {
                    matches!(phase, "on" | "waiting").then(|| approved(&f.path))
                };
                f.choose(Some(1));
                f.oauth = oauth;
                if phase == "waiting" {
                    f.report.state = State::Waiting;
                } else if phase == "login" {
                    f.report.state = State::Auth;
                }
                f.confirm = match phase {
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
                save_settings_frame(&surface, &format!("runtime-{name}-{stage}"), 824, 574);
            }
        }
    }

    #[test]
    fn privacy_drops_edits_and_blocks_external_account_navigation() {
        use crate::settings_host::Page;
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.connections.replacement = Some(Zeroizing::new("dummy-only".to_owned()));
        draft.sync_privacy(true);
        assert!(draft.connections.replacement.is_none());
        assert!(draft.form.privacy && draft.saved_privacy);
        draft.recall_page(Page::Connection(1));
        assert!(!draft.connections.detecting);
        // An unsaved opt-out must not expose an account either.
        draft.form.privacy = false;
        draft.recall_page(Page::Connection(2));
        assert!(!draft.connections.detecting);
        draft.sync_privacy(false);
        draft.recall_page(Page::Connection(3));
        assert!(draft.connections.detecting);
        draft.connections.replacement = Some(Zeroizing::new("dummy-only".to_owned()));
        draft.recall_page(Page::Add);
        assert!(draft.connections.replacement.is_none());
    }

    #[test]
    fn recovery_screens_keep_the_key_private_and_clear_it_on_account_switch() {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.page = 5;
        let mut surface = agentmochi_ui::surface::Surface::default();
        for (p, language, label, editing) in [
            (Provider::Kimi, Language::ZhCn, "paused-kimi", false),
            (Provider::Kimi, Language::EnUs, "paused-kimi-en", false),
            (Provider::Openrouter, Language::ZhCn, "replace-key", true),
            (
                Provider::Siliconflow,
                Language::ZhCn,
                "local-siliconflow",
                false,
            ),
            (Provider::Cursor, Language::EnUs, "local-cursor-en", false),
        ] {
            let mut form = runtime(p);
            let row = &mut form.report.entries[0];
            row.target = match p {
                Provider::Kimi => Some("https://api.moonshot.cn/v1/users/me/balance".into()),
                Provider::Openrouter => Some("https://openrouter.ai/api/v1/key".into()),
                _ => None,
            };
            row.monitoring = p.uses_api_key();
            row.paused = row.monitoring;
            form.report.interval = 180;
            if editing {
                form.replacement = Some(Zeroizing::new("dummy-only".to_owned()));
            }
            draft.connections = form;
            draft.form.language = language;
            for _ in 0..2 {
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(draft.draw(u).is_none())
                });
            }
            save_settings_frame(&surface, label, 824, 574);
            assert_eq!(draft.connections.replacement.is_some(), editing);
            draft.connections.choose(None);
            assert!(draft.connections.replacement.is_none());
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
                paused: false,
                runtime: None,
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
