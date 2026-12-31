use super::*;
use agentmochi_core::sprites::{Link, store::Local};
use agentmochi_ui::surface::Surface;
use std::sync::{Arc, Mutex};

#[test]
fn only_visible_install_button_starts_one_transfer_and_close_can_keep_or_abort() {
    use agentmochi_ui::egui::{Event, PointerButton, pos2};
    let mut draft = Draft::new(
        SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300),
        "",
    );
    draft.page = 3;
    draft.sprites = ready();
    let (tx, rx) = std::sync::mpsc::channel();
    draft.sprites.jobs.service = Some(Arc::new(move |job, p, ctl| {
        tx.send((job, p)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while ctl.check().is_ok() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(Problem::Cancelled)
    }));
    let mut surface = Surface::default();
    let mut click = |x, y| {
        let pos = pos2(x, y);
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
            surface.frame(824, 574, 1., |ui| {
                background(ui);
                assert!(draft.draw(ui).is_none());
            });
        }
    };
    for (x, y) in [(241., 247.), (294., 247.), (695., 247.), (745., 272.)] {
        click(x, y);
        assert!(rx.try_recv().is_err());
    }
    click(745., 247.);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        (Job::Install, Pack::Claude)
    );
    assert!(rx.try_recv().is_err());
    draft.page = 0;
    assert!(!draft.allow_close());
    assert_eq!(draft.page, 3);
    assert!(draft.sprites.close_choice(false).is_none());
    assert!(!draft.sprites.jobs.progress().unwrap().stopping);
    assert!(!draft.allow_close());
    assert!(matches!(
        draft.sprites.close_choice(true),
        Some(Command::Close)
    ));
    assert!(draft.allow_close());
    draft.sprites.finish();
    assert!(!draft.sprites.jobs.busy());
}

#[test]
fn preview_only_codex_and_monitoring_messages_do_not_imply_authorization() {
    let mut f = ready();
    for p in [Pack::Gemini, Pack::Qwen, Pack::Doubao, Pack::Grok] {
        assert!(!f.can_connect(p));
        assert!(f.usage(p, true).contains("Preview only"));
    }
    assert_eq!(
        f.description(Pack::ChatGpt, false),
        "Codex · 未连接，可预览"
    );
    f.links.0[Pack::ChatGpt as usize] = active();
    assert!(f.can_connect(Pack::ChatGpt));
    assert_eq!(f.description(Pack::ChatGpt, true), "Codex · Monitoring off");
    f.links.0[Pack::ChatGpt as usize].monitored_until = f.now + 300;
    assert!(!f.can_connect(Pack::ChatGpt));
    assert_eq!(f.description(Pack::ChatGpt, false), "Codex · 已开启监控");
    assert!(f.usage(Pack::Claude, false).contains("未连接"));
    f.links.0[0] = active();
    assert_eq!(f.usage(Pack::Claude, false), "未开启监控");
    f.links.0[0].monitored_until = f.now + 800;
    assert!(!f.can_connect(Pack::Claude));
    assert_eq!(f.usage(Pack::Claude, false), "已开启监控");
    f.privacy(true);
    assert!(!f.can_connect(Pack::ChatGpt));
    assert_eq!(
        f.description(Pack::ChatGpt, true),
        "Codex · Alerts and preview"
    );
    assert!(!f.can_connect(Pack::Kimi));
    assert_eq!(f.usage(Pack::Claude, false), "可用于预警与预览");
}

#[test]
fn active_recommendations_are_opt_in_and_private_mode_clears_unsubmitted_selection() {
    let mut f = ready();
    let mut links = Links::default();
    links.0[0] = active();
    links.0[1] = active();
    links.0[4] = active(); // Cursor has no supported quota source.
    f.update_links(links);
    assert_eq!(f.count(), 2);
    assert!(f.selected().is_empty());
    f.selecting = true;
    f.pick(true);
    assert_eq!(f.selected(), vec![Pack::Claude, Pack::ChatGpt]);
    f.chosen.remove(&Pack::Claude);
    f.chosen.insert(Pack::Doubao);
    f.invalidate(Provider::Codex);
    f.update_links(links);
    assert_eq!(f.count(), 1);
    assert_eq!(f.selected(), vec![Pack::ChatGpt, Pack::Doubao]);
    f.privacy(true);
    assert_eq!(f.count(), 0);
    assert!(!f.selecting && f.chosen.is_empty());
    f.privacy(false);
    f.now += 601;
    assert_eq!(f.count(), 0);
}

#[test]
fn one_inline_offer_shares_the_queue_and_seen_is_distinct_from_ignored() {
    let mut f = ready();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    f.jobs.service = Some(Arc::new(move |job, p, _| {
        log.lock().unwrap().push((job, p));
        Ok(Local {
            seen: true,
            ignored: job == Job::Dismiss,
            ..Local::default()
        })
    }));
    f.connected(Provider::ClaudeCode);
    assert!(f.inline.is_none());
    f.links.0[0] = active();
    f.check_offer();
    settle(&mut f);
    assert_eq!(f.inline, Some(Pack::Claude));
    assert!(f.recommended(Pack::Claude));
    f.hide_offer();
    f.connected(Provider::ClaudeCode);
    assert_eq!(f.inline, None);
    assert_eq!(*calls.lock().unwrap(), [(Job::Seen, Pack::Claude)]);
    f.jobs.submit(Job::Dismiss, [Pack::Claude]);
    settle(&mut f);
    f.connected(Provider::ClaudeCode);
    assert_eq!(f.count(), 0);
    assert!(f.jobs.installable(Pack::Claude));
    f.links.0[2] = active();
    f.jobs.local[2].custom = true;
    f.connected(Provider::Deepseek);
    assert_eq!(f.count(), 0);
    assert!(f.inline.is_none());
    f.jobs.local[2] = Local {
        state: State::Installed,
        ..Local::default()
    };
    f.connected(Provider::Deepseek);
    assert!(!f.jobs.installable(Pack::DeepSeek));
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn revoking_or_losing_the_last_authorized_account_hides_the_offer() {
    let mut f = ready();
    let mut links = Links::default();
    links.0[0] = active();
    links.0[0].monitored_until = links.0[0].until;
    f.update_links(links);
    assert_eq!(f.count(), 1);
    links.0[0].monitored_until = 0;
    f.update_links(links);
    assert_eq!(f.count(), 0);
    links.0[0].until += 1;
    f.update_links(links);
    assert_eq!(f.count(), 1);
    links.0[0].multiple = true;
    f.update_links(links);
    f.invalidate(Provider::ClaudeCode);
    assert_eq!(f.count(), 1);
    f.update_links(Default::default());
    assert_eq!(f.count(), 0);
}

fn ready() -> Form {
    let mut f = Form::default();
    f.jobs.ready = true;
    f.now = now();
    f
}
fn active() -> Link {
    Link {
        configured: true,
        until: now() + 600,
        monitored_until: 0,
        multiple: false,
    }
}

fn settle(f: &mut Form) {
    let limit = std::time::Instant::now() + Duration::from_secs(5);
    while f.jobs.busy() {
        f.jobs.poll();
        assert!(std::time::Instant::now() < limit);
        std::thread::yield_now();
    }
}

#[test]
fn exact_choice_is_stable_across_refresh_and_language_and_install_is_explicit() {
    let mut f = ready();
    let log = Arc::new(Mutex::new(Vec::new()));
    let records = log.clone();
    f.jobs.service = Some(Arc::new(move |job, p, _| {
        if job == Job::Install {
            records.lock().unwrap().push(p);
            Ok(Local {
                state: State::Installed,
                bytes: p.info().bytes,
                ..Local::default()
            })
        } else {
            Ok(Local::default())
        }
    }));
    f.selecting = true;
    assert!(!f.install_selected());
    f.chosen.extend([Pack::Claude, Pack::Gemini]);
    f.refresh();
    settle(&mut f);
    assert_eq!(
        mib(f.selected().iter().map(|p| p.info().bytes).sum()),
        "37.46 MiB"
    );
    for en in [true, false] {
        Surface::default().frame(824, 574, 1., |u| {
            assert!(f.draw(u, en, &mut true, "").is_none());
        });
        assert_eq!(f.selected(), [Pack::Claude, Pack::Gemini]);
    }
    assert!(log.lock().unwrap().is_empty());
    assert!(f.install_selected());
    settle(&mut f);
    assert_eq!(*log.lock().unwrap(), vec![Pack::Claude, Pack::Gemini]);
    f.pick(false);
    assert_eq!(f.selected().len(), 6);
    f.end_selection();
    assert!(f.selected().is_empty());
}

#[test]
fn preview_menu_operates_without_accounts_or_an_alert_window() {
    use agentmochi_core::alerts::EventKind;
    use agentmochi_ui::egui::{Event, PointerButton, pos2};
    let mut draft = Draft::new(
        SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300),
        "",
    );
    draft.page = 3;
    draft.sprites = ready();
    draft.sprites.jobs.local[0] = Local {
        state: State::Installed,
        bytes: Pack::Claude.info().bytes,
        ..Default::default()
    };
    let mut surface = Surface::default();
    let mut click = |x, y, popup| {
        let pos = pos2(x, y);
        let mut selected = None;
        surface.input.events.push(Event::PointerMoved(pos));
        for pressed in [None, Some(true), Some(false), None, None] {
            if let Some(pressed) = pressed {
                surface.input.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
            surface.frame(824, 574, 1., |ui| {
                background(ui);
                if let Some(action) = draft.draw(ui) {
                    let Command::Preview(Some((p, kind))) = action else {
                        panic!("unexpected action")
                    };
                    assert_eq!(p, Pack::Claude);
                    selected = Some(kind);
                }
            });
        }
        if popup {
            save_settings_frame(&surface, "sprites-preview-menu", 824, 574);
        }
        selected
    };
    for (y, kind) in [
        (285., EventKind::Sleepy),
        (321., EventKind::Wilted),
        (357., EventKind::Panic),
    ] {
        assert!(click(635., 247., true).is_none());
        assert_eq!(click(637., y, false), Some(kind));
    }
}

#[test]
fn local_skin_action_and_window_buttons_are_independent() {
    use crate::settings_window::interaction::pointer_button;
    use agentmochi_ui::egui::{Event, pos2};
    let mut form = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
    for language in [Language::ZhCn, Language::EnUs] {
        form.language = language;
        let mut draft = Draft::new(form.clone(), "");
        draft.sprites = ready();
        draft.page = 3;
        let mut surface = Surface::default();
        for (x, y, skin) in [(755., 18., false), (801., 18., false), (690., 119., true)] {
            let pos = pos2(x, y);
            let mut clicked = (false, false);
            for input in [
                Event::PointerMoved(pos),
                pointer_button(pos, true),
                pointer_button(pos, false),
            ] {
                surface.input.events.push(input);
                surface.frame(1236, 861, 1.5, |ui| {
                    let (action, caption) = draft.frame(ui);
                    clicked.0 |= matches!(action, Some(Command::Skin(_)));
                    clicked.1 |= caption.is_some();
                });
            }
            assert_eq!(clicked, (skin, !skin));
            assert_eq!(draft.form.character_enabled, form.character_enabled);
        }
    }
}

#[test]
fn pages_render_from_offline_data_in_both_languages() {
    for en in [false, true] {
        for (dpi, scale) in [(100, 1.), (150, 1.5)] {
            let mut prefs =
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
            prefs.language = if en { Language::EnUs } else { Language::ZhCn };
            let mut draft = Draft::new(prefs, "");
            draft.page = 3;
            draft.sprites = ready();
            let (w, h) = ((824. * scale) as usize, (574. * scale) as usize);
            let mut surface = Surface::default();
            for (view, number) in ["browse", "manage", "select"].into_iter().zip(0..) {
                let f = &mut draft.sprites;
                if number > 0 {
                    draft.form.character_enabled = true;
                    f.links.0[0] = active();
                    f.links.0[1] = active();
                    f.links.0[1].monitored_until = f.links.0[1].until;
                    f.jobs.local[1] = Local {
                        state: State::Installed,
                        bytes: Pack::ChatGpt.info().bytes,
                        ..Local::default()
                    };
                    if number == 1 {
                        f.jobs.local[2] = Local {
                            state: State::Installed,
                            bytes: Pack::DeepSeek.info().bytes,
                            ..Default::default()
                        };
                        f.links.0[2] = active();
                        f.links.0[2].monitored_until = f.links.0[2].until;
                    } else {
                        f.jobs.local[2] = Local {
                            state: State::Damaged,
                            ..Default::default()
                        };
                    }
                }
                if number == 2 {
                    f.selecting = true;
                    f.chosen.extend([Pack::Claude, Pack::Gemini]);
                }
                for _ in 0..2 {
                    surface.frame(w, h, scale, |ui| {
                        assert!(draft.frame(ui).0.is_none());
                    });
                }
                assert!(surface.pixels.contains(&[255, 255, 255, 255]));
                let name = format!("sprites-{view}-{}-{dpi}", if en { "en" } else { "zh" });
                save_settings_frame(&surface, &name, w, h);
                if number == 2 {
                    crate::glass::high_contrast(surface.pixels.as_flattened_mut());
                    save_settings_frame(&surface, &format!("{name}-contrast"), w, h);
                }
            }
        }
    }
}
