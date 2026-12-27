use super::*;
use crate::services::Plans;
use agentmochi_core::subscriptions::{self, CURRENCIES, Overview, Plan, Problem, Task};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

#[derive(Default)]
pub(super) struct Form {
    pub service: Option<Plans>,
    pending: Option<Receiver<subscriptions::Result<Overview>>>,
    book: Overview,
    edit: Option<Plan>,
    removing: bool,
    error: Option<Problem>,
}
impl Form {
    pub fn open(&mut self) {
        if self.pending.is_none() {
            self.start(Task::Load)
        }
    }
    pub fn finish(&mut self) {
        if let Some(rx) = self.pending.take() {
            let _ = rx.recv();
        }
    }
    fn start(&mut self, task: Task) {
        let Some(service) = self.service.clone() else {
            return;
        };
        self.error = None;
        let (tx, rx) = sync_channel(1);
        if std::thread::Builder::new()
            .name("subscription-ledger".into())
            .spawn(move || {
                let _ = tx.send(service(task));
            })
            .is_ok()
        {
            self.pending = Some(rx)
        } else {
            self.error = Some(Problem::Storage)
        }
    }
    fn poll(&mut self, u: &Ui) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => u
                .ctx()
                .request_repaint_after(std::time::Duration::from_millis(100)),
            result => {
                self.pending = None;
                match result.unwrap_or(Err(Problem::Storage)) {
                    Ok(book) => {
                        self.book = book;
                        self.edit = None;
                        self.removing = false;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
    }
    fn unused(&self) -> Option<Plan> {
        self.book
            .accounts
            .iter()
            .find(|a| !self.book.plans.iter().any(|p| p.id == a.id))
            .map(Plan::new)
    }
    fn fields(&mut self, u: &mut Ui, en: bool) {
        let t = |zh, eng| if en { eng } else { zh };
        let Some(plan) = &mut self.edit else { return };
        let known = self.book.plans.iter().any(|p| p.id == plan.id);
        group(u, |u| {
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(t("账号", "Account"));
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    let name = |a: &agentmochi_core::model::Account| {
                        format!(
                            "{}   {}   #{}",
                            service_name(a.provider),
                            a.alias.chars().take(16).collect::<String>(),
                            a.id
                        )
                    };
                    let current = self
                        .book
                        .accounts
                        .iter()
                        .find(|a| a.id == plan.id)
                        .map(name)
                        .unwrap_or_default();
                    if known {
                        u.add(Label::new(current).truncate());
                    } else {
                        picker("plan-account", 286., 238.)
                            .selected_text(current)
                            .show_ui(u, |u| {
                                for a in &self.book.accounts {
                                    if self.book.plans.iter().any(|p| p.id == a.id) {
                                        continue;
                                    }
                                    if nav(
                                        u,
                                        &name(a),
                                        a.id == plan.id,
                                        Some(Symbol::Service(
                                            agentmochi_core::summary::provider_mark(a.provider),
                                        )),
                                    ) {
                                        plan.id = a.id;
                                        plan.provider = a.provider;
                                        u.close();
                                    }
                                }
                            });
                    }
                });
            });
            field(u, t("套餐名称", "Plan name"), &mut plan.title, 268.);
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(t("计费周期", "Billing cycle"));
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    let cycle = |yearly| {
                        if yearly {
                            t("每年", "Yearly")
                        } else {
                            t("每月", "Monthly")
                        }
                    };
                    picker("billing-cycle", 142., 124.)
                        .selected_text(cycle(plan.yearly))
                        .show_ui(u, |u| {
                            for yearly in [false, true] {
                                if nav(u, cycle(yearly), plan.yearly == yearly, None) {
                                    plan.yearly = yearly;
                                    u.close()
                                }
                            }
                        });
                });
            });
            u.horizontal(|u| {
                u.set_height(ROW);
                u.label(t("每期费用", "Price per cycle"));
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    picker("currency", 94., 232.)
                        .selected_text(&plan.currency)
                        .show_ui(u, |u| {
                            for c in CURRENCIES {
                                if nav(u, c, c == plan.currency, None) {
                                    plan.currency = c.into();
                                    u.close()
                                }
                            }
                        });
                    u.add(
                        TextEdit::singleline(&mut plan.price)
                            .char_limit(12)
                            .hint_text("0.00")
                            .desired_width(166.)
                            .margin(Margin::symmetric(9, 5)),
                    );
                });
            });
            field(u, t("下一次续费", "Next renewal"), &mut plan.next, 124.);
            u.label(
                RichText::new(t(
                    "日期格式为 YYYY-MM-DD。实际续费和取消仍在服务商处操作。",
                    "Use YYYY-MM-DD. Manage payments or cancellations with the provider.",
                ))
                .color(SUB)
                .size(13.),
            );
        });
    }
    pub fn draw(&mut self, ui: &mut Ui, en: bool) -> Option<Command> {
        self.poll(ui);
        let t = |zh, eng| if en { eng } else { zh };
        let mut action = None;
        let mut task = None;
        let busy = self.pending.is_some();
        let editing = self.edit.is_some();
        let today = subscriptions::today();
        body(ui, ("plans", editing), |u| {
            u.add_enabled_ui(!busy, |u| {
                if self.removing {
                    group(u, |u| {
                        if let Some(p) = &self.edit {
                            u.label(RichText::new(&p.title).size(17.));
                        }
                        u.label(t("只移除本地续费记录，服务商仍会按原方式计费。", "Removing a record does not cancel billing with your provider."));
                    });
                } else if editing {
                    self.fields(u, en)
                } else if self.book.plans.is_empty() {
                    group(u, |u| {
                        u.label(t("记录下一次续费", "Track your next renewal"));
                        u.label(
                            RichText::new(t("每个账号可记录一个套餐，按币种分别计算每月费用。", "Track one plan per account. Monthly totals are grouped by currency."))
                                .color(SUB)
                                .size(13.),
                        );
                    });
                } else {
                    group(u, |u| {
                        for (currency, monthly) in self.book.monthly() {
                            u.horizontal(|u| {
                                u.set_height(ROW);
                                u.label(t("每月折合", "Monthly equivalent"));
                                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                    u.label(RichText::new(format!("{monthly:.2} {currency}")).size(19.));
                                });
                            });
                        }
                    });
                    for p in &self.book.plans {
                        group(u, |u| {
                            let days = p.days(&today).ok();
                            let due = match days {
                                Some(0) => t("今天续费", "Due today").to_owned(),
                                Some(n) if n < 0 => t("日期已过", "Past due").to_owned(),
                                Some(n) if en => format!("In {n} days"),
                                Some(n) => format!("{n} 天后"),
                                _ => "—".into(),
                            };
                            u.horizontal(|u| {
                                u.set_height(ROW);
                                u.allocate_ui_with_layout(vec2(300., ROW), Layout::left_to_right(Align::Center), |u| {
                                    u.add(Label::new(RichText::new(format!("{}  ·  {}", service_name(p.provider), p.title)).size(16.)).truncate());
                                });
                                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                    let cycle = if p.yearly { t("年", "year") } else { t("月", "month") };
                                    u.label(format!("{} {} / {cycle}", p.price, p.currency));
                                });
                            });
                            let alias = self.book.accounts.iter().find(|a| a.id == p.id).map(|a| a.alias.as_str()).unwrap_or("");
                            u.add(Label::new(RichText::new(format!("{alias}  #{}    ·    {}    {due}", p.id, p.next)).size(13.).color(SUB)).truncate());
                            u.add_space(8.);
                            u.horizontal(|u| {
                                if u.button(t("编辑", "Edit")).clicked() {
                                    self.edit = Some(p.clone());
                                    self.error = None;
                                }
                                if u.button(t("顺延一期", "Next cycle")).clicked() {
                                    task = Some(Task::Advance(p.clone()));
                                }
                                if u.button(t("移除", "Remove")).clicked() {
                                    self.edit = Some(p.clone());
                                    self.removing = true;
                                }
                            });
                        });
                    }
                }
            });
        });
        footer(ui, |u| {
            if let Some(p) = &self.edit {
                let label = if self.removing {
                    t("确认移除", "Remove record")
                } else {
                    t("保存订阅", "Save plan")
                };
                if u.add_enabled_ui(!busy, |u| primary(u, label).clicked())
                    .inner
                {
                    task = Some(if self.removing {
                        Task::Remove(p.clone())
                    } else {
                        Task::Save {
                            old: self.book.plans.iter().find(|v| v.id == p.id).cloned(),
                            new: p.clone(),
                        }
                    })
                }
                if u.add_enabled(!busy, Button::new(t("取消", "Cancel")))
                    .clicked()
                {
                    self.edit = None;
                    self.removing = false;
                    self.error = None;
                }
            } else {
                let unused = self.unused();
                let label = if unused.is_none() {
                    t("添加账号", "Add account")
                } else {
                    t("添加订阅", "Add plan")
                };
                if u.add_enabled_ui(!busy, |u| primary(u, label).clicked())
                    .inner
                {
                    if unused.is_none() {
                        action = Some(Command::Add(Provider::Deepseek))
                    } else {
                        self.edit = unused;
                        self.error = None
                    }
                }
                if u.button(t("关闭", "Close")).clicked() {
                    action = Some(Command::Close);
                }
            }
            let notice = if busy {
                t("正在处理…", "Working…")
            } else {
                self.error.map(|e| e.label(en)).unwrap_or("")
            };
            u.add(Label::new(RichText::new(notice).size(13.).color(SUB)).wrap());
        });
        if let Some(task) = task {
            self.start(task)
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::model::Account;
    #[test]
    fn ledger_and_privacy_frames() {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        let a = Account {
            id: 1,
            provider: Provider::Codex,
            alias: "Work".into(),
            enabled: true,
        };
        let b = Account {
            id: 2,
            provider: Provider::ClaudeCode,
            alias: "Research".into(),
            enabled: true,
        };
        let p = Plan {
            title: "Plus".into(),
            price: "20.00".into(),
            next: subscriptions::today(),
            ..Plan::new(&a)
        }
        .prepare(None)
        .unwrap();
        let q = Plan {
            title: "Pro".into(),
            price: "180.00".into(),
            yearly: true,
            next: p.advance().unwrap().next,
            ..Plan::new(&b)
        }
        .prepare(None)
        .unwrap();
        draft.plans.book = Overview {
            accounts: vec![a, b],
            plans: vec![p.clone(), q],
        };
        let mut surface = agentmochi_ui::surface::Surface::default();
        for (name, page, private, edit) in [
            ("subscriptions", 7, false, false),
            ("plan-editor", 7, false, true),
            ("privacy", 0, true, false),
            ("plan-masked", 7, true, false),
        ] {
            draft.page = page;
            draft.saved_privacy = private;
            draft.form.privacy = private && page == 0;
            draft.plans.edit = edit.then(|| p.clone());
            for _ in 0..2 {
                surface.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(draft.draw(u).is_none())
                });
            }
            assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            save_settings_frame(&surface, name, 824, 574);
        }
    }
}
