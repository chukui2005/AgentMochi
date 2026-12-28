//! Opt-in real Explorer check. The test binary has no account reader, credentials
//! or network transport. Leave the taskbar open for the first measurement.
use super::*;
use agentmochi_core::{
    alerts::EventKind,
    model::{Account, Provider},
    settings::Settings,
    summary::{Cell as Reading, SummaryMode, Tone},
};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Shell::{NIN_BALLOONHIDE, NIN_BALLOONSHOW, NIN_BALLOONTIMEOUT};

#[derive(Default, Debug)]
struct Observation {
    mounted: bool,
    hidden: bool,
    checked: usize,
    duplicate: bool,
    shown: usize,
    suppressed: usize,
    expired: usize,
}

thread_local! {
    static OBS: RefCell<Observation> = RefCell::default();
}

pub(super) fn observe(runtime: &TrayRuntime) {
    let mounted = runtime
        .overlay
        .borrow()
        .as_ref()
        .is_some_and(|w| w.reserved());
    OBS.with_borrow_mut(|o| {
        o.mounted = mounted;
        o.hidden = runtime.shell_hidden.get();
        o.duplicate |= o.mounted && !o.hidden;
        o.checked += 1;
    });
}

pub(super) fn callback(id: WPARAM, message: LPARAM) {
    if id == TRAY_ICON_ID as usize {
        OBS.with_borrow_mut(|o| match message as u32 & 0xffff {
            NIN_BALLOONSHOW => o.shown += 1,
            NIN_BALLOONHIDE => o.suppressed += 1,
            NIN_BALLOONTIMEOUT => o.expired += 1,
            _ => {}
        });
    }
}

struct Fixture {
    started: Instant,
    sent: Rc<Cell<Option<Instant>>>,
    route: String,
}

impl TrayBackground for Fixture {
    fn start(&mut self) {}
    fn stop(&mut self) {}
    fn settings(&self) -> Settings {
        let mut settings = Settings::default();
        settings.alerts.toast_enabled = true;
        settings.alerts.character_enabled = false;
        settings
    }
    fn panel(&self) -> Panel {
        let mut p = Panel::default();
        p.preferences.mode = SummaryMode::Ball;
        p.preferences.visible = self.route != "hidden";
        p.summary.visible = p.preferences.visible;
        if self.route != "empty" {
            p.indicators.push(crate::Indicator {
                account_id: 1,
                ..Default::default()
            });
            p.rows.push(crate::Detail {
                private: false,
                account: Account {
                    id: 1,
                    provider: Provider::ClaudeCode,
                    alias: "QA".into(),
                    enabled: true,
                },
                urgent: false,
                hover: Default::default(),
                lines: vec!["QA".into()],
                confirmation: None,
            });
            if p.summary.visible {
                p.summary.cells.push(Reading {
                    mark: "CL".into(),
                    text: "15%".into(),
                    percent: Some(15),
                    tone: Tone::Yellow,
                });
            }
        }
        p
    }
    fn take_events(&self) -> Vec<UiEvent> {
        let ready = OBS.with_borrow(|o| {
            o.checked > 1 && o.mounted == (self.route != "hidden") && o.mounted == o.hidden
        });
        if self.started.elapsed() >= Duration::from_secs(25)
            || self
                .sent
                .get()
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(9))
        {
            // The tray runs on this test thread. Quit only its own message loop.
            unsafe { PostQuitMessage(0) };
        } else if ready && self.sent.get().is_none() {
            self.sent.set(Some(Instant::now()));
            // A newly empty profile has nothing to monitor. Exercise an event
            // that was already queued before the last account was disabled.
            return vec![UiEvent {
                account_id: 1,
                provider: Provider::ClaudeCode,
                kind: EventKind::Sleepy,
                title: "AgentMochi · 本机验收".into(),
                body: format!("模拟提醒，不涉及真实账号（{}）", self.route),
                language: Language::ZhCn,
            }];
        }
        vec![]
    }
}

#[test]
#[ignore = "Posts one real Windows test notification, requires an unused taskbar slot"]
fn desktop_notification() {
    let route = std::env::var("MOCHI_TEST_NOTIFY").expect("choose ring, empty or hidden");
    assert!(matches!(route.as_str(), "ring" | "empty" | "hidden"));
    assert!(!crate::desktop_dnd() && !crate::desktop_fullscreen());
    let sent = Rc::new(Cell::new(None));
    let fixture = Fixture {
        started: Instant::now(),
        sent: sent.clone(),
        route: route.clone(),
    };
    run(Some(Box::new(fixture)), false).unwrap();
    let result = OBS.take();
    eprintln!("{route}: {result:?}");
    assert!(sent.get().is_some(), "route never became ready");
    assert_eq!(result.mounted, route != "hidden");
    assert_eq!(result.mounted, result.hidden);
    assert!(!result.duplicate);
    assert_eq!(
        result.shown, 1,
        "expected exactly one Shell display callback"
    );
}
