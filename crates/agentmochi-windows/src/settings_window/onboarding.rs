use super::*;
use agentmochi_core::{accounts::validate_alias, model::Provider};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use zeroize::{Zeroize, Zeroizing};
pub(super) const SERVICES: [(Provider, &str); 9] = [
    (Provider::Deepseek, "DeepSeek"),
    (Provider::Kimi, "Kimi"),
    (Provider::Glm, "GLM"),
    (Provider::Openrouter, "OpenRouter"),
    (Provider::ClaudeCode, "Claude Code"),
    (Provider::Codex, "Codex"),
    (Provider::GithubCopilot, "GitHub Copilot"),
    (Provider::Cursor, "Cursor"),
    (Provider::Siliconflow, "SiliconFlow"),
];

pub(super) fn access_note(provider: Provider, en: bool) -> &'static str {
    let (zh, eng) = match provider {
        Provider::Deepseek => (
            "使用 DeepSeek API Key 按币种查询账户可用余额。",
            "Check your balance by currency with a DeepSeek API key.",
        ),
        Provider::Kimi => (
            "使用 Kimi 国内站 API Key 查询可用余额，含代金券。",
            "Use a Kimi China API key to check the available balance, including vouchers.",
        ),
        Provider::Glm => (
            "使用智谱中国站个人 Coding Plan 密钥查询套餐额度。",
            "Check your personal GLM Coding Plan quota with a Zhipu China key.",
        ),
        Provider::Openrouter => (
            "查询当前 API Key 的限额和用量。未设限时只显示用量。",
            "Check this API key’s limit and usage. Keys without a limit show usage only.",
        ),
        Provider::ClaudeCode => (
            "配置 Claude Code 状态栏后，仅读取它发来的 5 小时和 7 天额度样本。",
            "Set up the Claude Code status line to read its local 5-hour and 7-day samples.",
        ),
        Provider::Codex => (
            "先用 ChatGPT 登录 Codex，再选本机程序或 OAuth 查询额度和积分。",
            "Sign in to Codex with ChatGPT. Choose the local app or OAuth to check limits and credits.",
        ),
        Provider::GithubCopilot => (
            "请先登录 GitHub Copilot，再选择本机 copilot-runtime.exe 查询高级请求额度。",
            "Sign in to GitHub Copilot, then choose copilot-runtime.exe to check premium requests.",
        ),
        Provider::Cursor => (
            "仅限本地记录。Cursor 团队支出无法换算为个人剩余额度。",
            "Local entry only. Cursor team spending cannot show personal quota remaining.",
        ),
        Provider::Siliconflow => (
            "仅限本地记录。SiliconFlow 中国站原余额接口已停用。",
            "Local entry only. SiliconFlow China retired its balance endpoint.",
        ),
    };
    if en { eng } else { zh }
}

#[derive(Default)]
pub(super) struct Form {
    pub creator: Option<crate::AccountCreator>,
    service: usize,
    alias: String,
    key: Zeroizing<String>,
    pending: Option<Receiver<Option<u64>>>,
    message: String,
    added: Option<u64>,
}
impl Form {
    pub fn prepare(&mut self, provider: Provider) {
        if self.pending.is_some() {
            return;
        }
        self.clear_key();
        self.alias.clear();
        self.message.clear();
        self.added = None;
        self.service = SERVICES
            .iter()
            .position(|(p, _)| *p == provider)
            .unwrap_or_default();
    }
    pub fn finish(&mut self) {
        self.clear_key();
        if let Some(pending) = self.pending.take() {
            // A close must not interrupt an already confirmed local write.
            let _ = pending.recv();
        }
    }
    pub fn clear_key(&mut self) {
        self.key.zeroize()
    }
    fn fields(&mut self, u: &mut Ui, en: bool) {
        let tr = |zh, eng| if en { eng } else { zh };

        group(u, |u| {
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(tr("服务", "Service"));
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    service_picker(
                        u,
                        picker("account_service", 216., 348.),
                        Some(SERVICES[self.service].0),
                        "",
                        |u| {
                            for (i, (provider, name)) in SERVICES.iter().enumerate() {
                                let mark = agentmochi_core::summary::provider_mark(*provider);
                                if nav(u, name, i == self.service, Some(Symbol::Service(mark))) {
                                    if self.service != i {
                                        self.clear_key();
                                        self.message.clear();
                                        self.added = None;
                                        self.service = i;
                                    }
                                    u.close();
                                }
                            }
                        },
                    );
                });
            });
            field(u, tr("账号名称", "Account name"), &mut self.alias, 216.);
            if SERVICES[self.service].0.uses_api_key() {
                u.horizontal(|u| {
                    u.set_height(ROW);
                    u.label("API Key");
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        let mut out = TextEdit::singleline(&mut *self.key)
                            .id_salt(("private-key", self.service))
                            .password(true)
                            .desired_width(216.)
                            .margin(Margin::symmetric(9, 5))
                            .show(u);
                        out.state.clear_undoer();
                    });
                });
            }
        });
        let provider = SERVICES[self.service].0;
        u.add(
            Label::new(
                RichText::new(access_note(provider, en))
                    .size(14.)
                    .color(SUB),
            )
            .wrap(),
        );
        if !provider.local_only() {
            u.add_space(6.);
            let note = if provider.uses_api_key() {
                tr(
                    "Windows 在本机加密保存密钥。添加后不会自动查询。",
                    "Windows encrypts the key locally. Adding it does not start a query.",
                )
            } else {
                tr(
                    "添加账号不会开启后台监控。",
                    "Background monitoring stays off.",
                )
            };
            u.add(Label::new(RichText::new(note).size(14.).color(SUB)).wrap());
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, en: bool) -> Option<Command> {
        let tr = |zh, eng| if en { eng } else { zh };
        let mut connect = None;
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => ui
                    .ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100)),
                result => {
                    self.pending = None;
                    if let Ok(Some(id)) = result {
                        self.message.clear();
                        if matches!(
                            SERVICES[self.service].0,
                            Provider::Deepseek | Provider::Codex
                        ) {
                            self.clear_key();
                            connect = Some(id);
                        } else {
                            self.added = Some(id);
                        }
                    } else {
                        self.message = tr(
                            "保存失败，请检查本机配置与写入权限。",
                            "Save failed. Check configuration and permissions.",
                        )
                        .into()
                    }
                }
            }
        }
        if let Some(id) = self.added {
            let provider = SERVICES[self.service].0;
            let local = provider.local_only();
            let mut action = None;
            header(
                ui,
                tr("账号已添加", "Account added"),
                if local {
                    tr("账号仅保存在本机。", "Saved on this PC only.")
                } else {
                    tr(
                        "账号保存在本机。可在「连接与授权」管理监控。",
                        "Saved on this PC. Manage monitoring in Connections.",
                    )
                },
            );
            body(ui, ("added", id), |u| {
                group(u, |u| {
                    u.horizontal(|u| {
                        account_icon(
                            u,
                            agentmochi_core::summary::provider_mark(SERVICES[self.service].0),
                        );
                        u.add_space(4.);
                        u.vertical(|u| {
                            u.label(
                                RichText::new(format!(
                                    "{}   {}",
                                    SERVICES[self.service].1,
                                    self.alias.trim()
                                ))
                                .size(19.),
                            );
                            u.label(
                                RichText::new(format!(
                                    "#{id}    {}",
                                    if local {
                                        access_note(provider, en)
                                    } else {
                                        tr(
                                            "添加账号不会自动查询。",
                                            "Adding an account does not start a query.",
                                        )
                                    }
                                ))
                                .color(SUB),
                            );
                        });
                    });
                });
            });
            footer(ui, |u| {
                if !local && primary(u, tr("连接与授权", "Connections")).clicked() {
                    action = Some(Command::Connect(id));
                }
                let details = tr("账号详情", "Account details");
                if (if local {
                    primary(u, details)
                } else {
                    u.button(details)
                })
                .clicked()
                {
                    action = Some(Command::Details(id));
                }
                if u.button(tr("继续添加", "Add another")).clicked() {
                    self.added = None;
                    self.alias.clear();
                    self.message.clear();
                }
                if u.button(tr("关闭", "Close")).clicked() {
                    action = Some(Command::Close);
                }
            });
            return action;
        }
        let (zh, eng, sub, desc) = PAGES[4];
        header(ui, if en { eng } else { zh }, if en { desc } else { sub });
        // The host dispatches commands after painting. Keep this last frame
        // visible and locked until the connection page takes over.
        let busy = self.pending.is_some() || connect.is_some();
        body(ui, 4, |u| {
            u.add_enabled_ui(!busy, |u| self.fields(u, en));
        });
        let mut action = connect.map(Command::Connect);
        footer(ui, |u| {
            if u.add_enabled_ui(!busy, |u| {
                primary(u, tr("添加账号", "Add account")).clicked()
            })
            .inner
            {
                let name = self.alias.trim();
                let key = self.key.trim();
                if !validate_alias(name) {
                    self.message = tr(
                        "请输入 1–64 个字符的账号名称。",
                        "Enter a name of 1–64 characters.",
                    )
                    .into()
                } else if SERVICES[self.service].0.uses_api_key()
                    && !agentmochi_core::accounts::valid_api_key(key.as_bytes())
                {
                    self.message = tr(
                        "请使用不含空格的 ASCII 密钥，最长 16 KiB。",
                        "Use a visible ASCII key without spaces, up to 16 KiB.",
                    )
                    .into()
                } else if let Some(create) = self.creator.clone() {
                    let name = name.to_owned();
                    let key = Zeroizing::new(key.to_owned());
                    self.clear_key();
                    let provider = SERVICES[self.service].0;
                    let (tx, rx) = mpsc::channel();
                    self.pending = Some(rx);
                    self.message = tr("正在保存…", "Saving…").into();
                    let _ = std::thread::Builder::new()
                        .name("local-account".into())
                        .spawn(move || {
                            let _ = tx.send(create(provider, name, key));
                        });
                    u.ctx().request_repaint();
                } else {
                    self.message = tr("账号服务不可用。", "Account service unavailable.").into()
                }
            }
            if u.add(Button::new(tr("关闭", "Close")).min_size(vec2(80., 32.)))
                .clicked()
            {
                action = Some(Command::Close)
            }
            u.label(RichText::new(&self.message).size(13.).color(SUB));
        });
        if connect.is_some() {
            self.alias.clear();
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_ui::{
        egui::{Event, PointerButton, pos2},
        surface::Surface,
    };

    #[test]
    fn saved_account_opens_its_own_connection_without_starting_a_query() {
        for provider in [Provider::Deepseek, Provider::Codex, Provider::Kimi] {
            let mut form = Form::default();
            form.prepare(provider);
            form.alias.push_str("Work");
            let (tx, rx) = mpsc::channel();
            form.pending = Some(rx);
            tx.send(Some(42)).unwrap();
            let mut action = None;
            Surface::default().frame(824, 574, 1., |u| {
                if let Some(cmd) = form.draw(u, false) {
                    action = Some(cmd);
                }
            });
            if provider == Provider::Kimi {
                assert!(action.is_none());
                assert_eq!(form.added, Some(42));
            } else {
                assert!(matches!(action, Some(Command::Connect(42))));
                assert!(form.alias.is_empty() && form.key.is_empty() && form.added.is_none());
            }
        }
    }

    #[test]
    fn service_picker_exposes_the_last_service_and_clears_a_previous_draft() {
        let mut form = Form::default();
        let mut surface = Surface::default();
        let mut click = |form: &mut Form, x, y| {
            let pos = pos2(x, y);
            surface.input.events.push(Event::PointerMoved(pos));
            for state in [None, Some(true), Some(false), None, None] {
                if let Some(pressed) = state {
                    surface.input.events.push(Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Default::default(),
                    });
                }
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(form.draw(u, false).is_none());
                });
            }
        };
        form.key.push_str("local-test-only");
        click(&mut form, 584., 119.);
        click(&mut form, 611., 462.);
        assert_eq!(SERVICES[form.service].0, Provider::Siliconflow);
        assert!(form.key.is_empty());
        click(&mut form, 660., 119.);
        click(&mut form, 615., 157.);
        assert_eq!(SERVICES[form.service].0, Provider::Deepseek);
    }
}
