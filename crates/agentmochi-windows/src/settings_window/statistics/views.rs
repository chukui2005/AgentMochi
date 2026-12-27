use super::*;

fn number(n: u64) -> String {
    let raw = n.to_string();
    let mut out = String::with_capacity(24);
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c)
    }
    out
}
fn amounts(u: &mut Ui, c: Count, en: bool) {
    let labels = if en {
        ["Total tokens", "Input", "Output"]
    } else {
        ["Token 总量", "输入", "输出"]
    };
    let counts = [Some(c.total_tokens), c.input_tokens, c.output_tokens];
    u.columns(3, |cols| {
        for (i, col) in cols.iter_mut().enumerate() {
            muted(col, labels[i]);
            let s = counts[i].map(number).unwrap_or_else(|| "—".into());
            let size = if s.len() > 14 {
                15.
            } else if i == 0 {
                22.
            } else {
                19.
            };
            col.add(Label::new(RichText::new(&s).size(size)).truncate())
                .on_hover_text(s);
        }
    });
}
fn chart(u: &mut Ui, window: &Daily, en: bool) {
    let (r, _) = u.allocate_exact_size(vec2(u.available_width(), 130.), Sense::hover());
    let peak = window
        .dates
        .iter()
        .filter_map(|d| d.1)
        .max()
        .unwrap_or_default()
        .max(1);
    let slots = window.dates.len();
    let width = r.width() / slots as f32;
    let axis = r.bottom() - 24.;
    let p = u.painter();
    for offset in [0., 40., 80.] {
        p.hline(r.x_range(), axis - offset, (1., LINE));
    }
    for (i, (date, value)) in window.dates.iter().enumerate() {
        let x = r.left() + (i as f32 + 0.5) * width;
        let cell = Rect::from_min_max(
            pos2(x - width * 0.5, r.top()),
            pos2(x + width * 0.5, r.bottom()),
        );
        let hover = u.interact(cell, u.id().with(("token", i)), Sense::hover());
        let label = match value {
            Some(v) => {
                let height = (80. * (*v as f64 / peak as f64) as f32).max(1.);
                let w = (width * 0.62).min(34.);
                let fill = if hover.hovered() || i + 1 == slots {
                    INK
                } else {
                    SUB
                };
                p.rect_filled(
                    Rect::from_min_max(pos2(x - w * 0.5, axis - height), pos2(x + w * 0.5, axis)),
                    2.,
                    fill,
                );
                let label = number(*v);
                if slots == 7 {
                    let display = if label.len() <= 9 {
                        label.clone()
                    } else if *v >= 1_000_000_000 {
                        format!("{:.1}B", *v as f64 / 1e9)
                    } else {
                        format!("{:.1}M", *v as f64 / 1e6)
                    };
                    p.text(
                        pos2(x, axis - height - 10.),
                        Align2::CENTER_CENTER,
                        display,
                        FontId::proportional(12.),
                        INK,
                    );
                }
                format!("{label} tokens")
            }
            None => {
                p.text(
                    pos2(x, axis - 9.),
                    Align2::CENTER_CENTER,
                    "–",
                    FontId::proportional(12.),
                    SUB,
                );
                if en {
                    "No report".to_owned()
                } else {
                    "缺报".to_owned()
                }
            }
        };
        if slots == 7 || (i % 7 == 0 && slots - i > 3) || i + 1 == slots {
            let left = x.clamp(r.left() + 20., r.right() - 20.);
            p.text(
                pos2(left, axis + 13.),
                Align2::CENTER_CENTER,
                &date[5..],
                FontId::proportional(12.),
                SUB,
            );
        }
        hover.on_hover_text(format!("{date}   {label}"));
    }
}
impl Form {
    pub(super) fn daily(&mut self, u: &mut Ui, en: bool) {
        let t = |zh, eng| if en { eng } else { zh };
        if self.deleting {
            group(u, |u| {
                u.label(t(
                    "清除已保存的 Token 日报？",
                    "Clear the saved token report?",
                ));
                muted(
                    u,
                    t(
                        "只清除本机摘要，保留原始文件。",
                        "The source file stays intact.",
                    ),
                );
            });
            return;
        }
        if self.preview.is_none() && self.book.report.is_none() {
            group(u, |u| {
                u.label(
                    RichText::new(t("导入每日 Token 用量", "Import daily token counts")).size(17.),
                );
                u.add_space(5.);
                muted(
                    u,
                    t(
                        "选择 ccusage 导出的 JSON 日报。预览后只保存日期和计数。",
                        "Choose a daily JSON report from ccusage. Preview first. Only dates and counts are saved.",
                    ),
                );
                u.add_space(9.);
                muted(
                    u,
                    t(
                        "自定义日报也可以导入。daily 中每行需提供日期和总量 totalTokens。",
                        "A JSON daily array with date or period and totalTokens also works.",
                    ),
                );
            });
            group(u, |u| {
                u.label(t("已连接 Sub2API？", "Using Sub2API?"));
                muted(
                    u,
                    t(
                        "切换到「站点用量」单次查询，或在「中转站」添加站点。",
                        "Open Relay usage for a single query, or add a site in Relays.",
                    ),
                );
            });
            return;
        }
        group(u, |u| {
            let old = self.month;
            u.horizontal(|u| {
                u.set_height(ROW);
                if let Some(report) = self.preview.as_ref().or(self.book.report.as_ref()) {
                    let end = report.last();
                    u.label(if en {
                        format!("Through {end}")
                    } else {
                        format!("截至 {end}")
                    });
                }
                u.with_layout(Layout::right_to_left(Align::Center), |u| {
                    choice(u, &mut self.month, true, t("30 天", "30 days"));
                    choice(u, &mut self.month, false, t("7 天", "7 days"));
                });
            });
            if self.month != old {
                self.rebuild()
            }
            if let Some(view) = &self.chart {
                amounts(u, view.totals, en);
                u.add_space(9.);
                chart(u, view, en);
                let days = view.reported;
                let all = view.dates.len();
                muted(
                    u,
                    if en {
                        format!("{days}/{all} days reported · Missing days are excluded.")
                    } else {
                        format!(
                            "已报告 {days} / {all} 天   ·   缺报日不计入总量，悬停查看单日读数。"
                        )
                    },
                );
            }
        });
        if let Some(r) = &self.preview {
            let (first, last, n) = (r.first(), r.last(), r.days());
            muted(
                u,
                if en {
                    format!(
                        "Preview · {first} — {last} · {n} rows. Saving replaces the local report."
                    )
                } else {
                    format!("导入预览   {first} 至 {last}，共 {n} 天。保存后替换本机日报。")
                },
            );
        } else {
            u.horizontal(|u| {
                if u.button(t("清除日报", "Clear report")).clicked() {
                    self.deleting = true;
                    self.error = None;
                }
                muted(
                    u,
                    t(
                        "仅汇总所选日报。输入与输出可能未包含缓存。",
                        "Report totals only. Input and output may exclude cached tokens.",
                    ),
                );
            });
        }
    }
    pub(super) fn relays(&mut self, u: &mut Ui, en: bool) {
        let t = |zh, eng| if en { eng } else { zh };
        if self.book.sites_unavailable {
            group(u, |u| {
                muted(
                    u,
                    t("无法读取已配置站点。", "Could not read configured sites."),
                )
            });
        } else if self.book.sources.is_empty() {
            group(u, |u| {
                u.label(t("暂无支持 Token 统计的站点", "No eligible sites"));
                muted(
                    u,
                    t(
                        "先到「中转站」添加并保存 Sub2API 站点。",
                        "Add and save a Sub2API site in Relays first.",
                    ),
                );
            });
        }
        let mut request = None;
        for site in &self.book.sources {
            let id = site.id;
            let url = format!("{}/v1/usage", site.site.endpoint.trim_end_matches('/'));
            group(u, |u| {
                u.horizontal(|u| {
                    u.set_height(ROW);
                    u.allocate_ui_with_layout(
                        vec2(278., ROW),
                        Layout::left_to_right(Align::Center),
                        |u| {
                            u.add(
                                Label::new(
                                    RichText::new(format!("{}   ·   Sub2API", site.site.alias))
                                        .size(16.),
                                )
                                .truncate(),
                            );
                        },
                    );
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        if self.confirm == Some(id) {
                            if primary(u, t("确认查询", "Confirm")).clicked() {
                                self.queried = None;
                                request = Some(Job::Site(Box::new(site.clone())))
                            }
                            if u.button(t("取消", "Cancel")).clicked() {
                                self.confirm = None
                            }
                        } else if u.button(t("查询用量", "Check usage")).clicked() {
                            self.confirm = Some(id);
                            self.error = None;
                        }
                    });
                });
                muted(u, url);
                if self.confirm == Some(id) {
                    muted(
                        u,
                        t(
                            "仅向上方地址发送一次携带本站密钥的 GET 请求。",
                            "Send one GET with this site's key to the URL above.",
                        ),
                    );
                }
                if let Some((_, usage)) = self.queried.filter(|(source, _)| *source == id) {
                    for (label, value) in [
                        (t("今日 · 站点时区", "Today · site time"), usage.today),
                        (t("累计", "Lifetime"), usage.total),
                    ] {
                        if let Some(c) = value {
                            u.separator();
                            u.label(label);
                            amounts(u, c, en);
                        }
                    }
                }
            });
        }
        if let Some(job) = request {
            self.start(job);
        }
    }
    pub(super) fn status(&mut self, u: &mut Ui, en: bool) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let mut action = None;
        group(u, |u| {
            u.label(t("官方状态页", "Service status pages"));
            u.horizontal_wrapped(|u| {
                for (provider, url) in STATUS {
                    if u.button(service_name(provider))
                        .on_hover_text(url)
                        .clicked()
                    {
                        action = Some(Command::Status(provider));
                    }
                }
            });
            muted(
                u,
                t(
                    "点击后用默认浏览器打开。应用不会轮询这些页面。",
                    "Opens in your browser on click. No background polling.",
                ),
            );
        });
        group(u, |u| {
            u.label(t("本机缓存", "Local cache"));
            muted(
                u,
                t(
                    "仅反映本机最近的采集结果。会话内临时额度只在仪表盘显示。",
                    "Local data only. Temporary session readings appear on the dashboard.",
                ),
            );
            for (account, state) in &self.book.accounts {
                u.horizontal(|u| {
                    u.set_height(ROW);
                    let (mark, _) = u.allocate_exact_size(vec2(25., 25.), Sense::hover());
                    agentmochi_ui::dashboard::draw_mark(
                        u.painter(),
                        mark,
                        agentmochi_core::summary::provider_mark(account.provider),
                        crate::icon::logo,
                    );
                    let title = format!(
                        "{}   {}   #{}",
                        service_name(account.provider),
                        account.alias,
                        account.id
                    );
                    u.allocate_ui_with_layout(
                        vec2(260., ROW),
                        Layout::left_to_right(Align::Center),
                        |u| {
                            u.add(Label::new(title).truncate());
                        },
                    );
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        if u.button(t("详情", "Details")).clicked() {
                            action = Some(Command::Details(account.id));
                        }
                        muted(
                            u,
                            match state {
                                DataState::Ok => t("最近采样正常", "Current"),
                                DataState::Stale => t("已过期", "Stale"),
                                DataState::AuthFailed => t("授权失效", "Auth expired"),
                                DataState::Unknown => t("暂无读数", "No data"),
                            },
                        );
                    });
                });
            }
            if self.book.accounts.is_empty() {
                muted(u, t("暂无启用的账号。", "No enabled accounts."));
            }
        });
        action
    }
}
