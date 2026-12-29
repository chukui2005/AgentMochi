//! One presentation per event. A shown sprite consumes its text fallback.
use super::{Panel, SUMMARY_POLL_MS, UiEvent, character_window};
use agentmochi_core::{model::Provider, settings::Settings};
use std::time::{Duration, Instant};

// Allow one animation and polling jitter, never a backlog after suspend.
const MAX_WAIT: Duration =
    Duration::from_millis(character_window::DURATION_MS as u64 + 2 * SUMMARY_POLL_MS as u64);
const MAX_PENDING: usize = 256;

#[derive(Default)]
pub(crate) struct Notices(Vec<(Instant, UiEvent)>);

pub(super) fn enabled(panel: &Panel, event: &UiEvent) -> bool {
    panel.rows.iter().any(|row| {
        let account = &row.account;
        account.enabled && (account.provider, account.id) == (event.provider, event.account_id)
    })
}

impl Notices {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn dismiss(&mut self, provider: Provider, id: u64) {
        self.0
            .retain(|(_, e)| (e.provider, e.account_id) != (provider, id));
    }

    /// A short full-screen session can start and end between two tray polls.
    pub fn discard_through(&mut self, at: Instant) {
        self.0.retain(|(created, _)| *created > at);
    }

    pub fn retain_enabled(&mut self, panel: &Panel) {
        self.0.retain(|(_, e)| enabled(panel, e));
    }

    pub fn route(
        &mut self,
        settings: &Settings,
        events: Vec<UiEvent>,
        now: Instant,
        mut already_shown: impl FnMut(&UiEvent) -> bool,
        mut play: impl FnMut(UiEvent) -> bool,
    ) {
        let redact = |event: &mut UiEvent| {
            if settings.privacy {
                event.redact(
                    crate::settings_window::service_name(event.provider),
                    settings.language,
                );
            }
        };
        self.0.retain_mut(|(created, e)| {
            redact(e);
            settings.alerts.toast_enabled && now.saturating_duration_since(*created) < MAX_WAIT
        });

        let mut next: Vec<UiEvent> = Vec::with_capacity(events.len());
        let mut selected: Option<usize> = None;
        let mut events = events.into_iter();
        while let Some(mut event) = events.next() {
            if events
                .as_slice()
                .iter()
                .any(|e| (e.provider, e.account_id) == (event.provider, event.account_id))
            {
                continue;
            }
            self.dismiss(event.provider, event.account_id);
            redact(&mut event);
            if already_shown(&event) {
                continue;
            }
            if settings.alerts.character_enabled
                && crate::event_shows_character(event.kind)
                && selected.is_none_or(|i| event.priority() > next[i].priority())
            {
                selected = Some(next.len());
            }
            next.push(event);
        }

        if let Some(i) = selected
            && play(next[i].clone())
        {
            next.remove(i);
        }
        if settings.alerts.toast_enabled {
            self.0.extend(next.into_iter().map(|e| (now, e)));
            self.0.drain(..self.0.len().saturating_sub(MAX_PENDING));
        }
    }

    /// Present one account and indicate how many other accounts also changed.
    pub fn batch(self) -> Option<(UiEvent, usize)> {
        let more = self.0.len().saturating_sub(1);
        let event = self.into_events().max_by_key(UiEvent::priority)?;
        Some((event, more))
    }

    pub fn into_events(self) -> impl Iterator<Item = UiEvent> {
        self.0.into_iter().map(|(_, e)| e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::{
        alerts::EventKind::{self, *},
        risk::RiskLevel,
    };

    fn item(account_id: u64, kind: EventKind) -> UiEvent {
        UiEvent {
            title: "private alias".into(),
            body: "private amount".into(),
            ..UiEvent::sample(account_id, kind)
        }
    }

    #[test]
    fn batch_selects_the_most_urgent_and_counts_distinct_remaining_accounts() {
        let mut settings = Settings::default();
        settings.alerts.character_enabled = false;
        let mut queue = Notices::default();
        assert!(Notices::default().batch().is_none());
        queue.route(
            &settings,
            vec![
                item(1, Wilted),
                item(2, Wilted),
                item(1, Recovered),
                item(3, Panic),
            ],
            Instant::now(),
            |_| false,
            |_| panic!(),
        );
        assert_eq!(queue.batch(), Some((item(2, Wilted), 2)));
    }

    #[test]
    fn failed_sign_in_outranks_a_regular_warning_but_a_network_error_does_not() {
        let mut settings = Settings::default();
        settings.alerts.character_enabled = false;
        for (level, winner) in [(RiskLevel::Emergency, 1), (RiskLevel::Warning, 2)] {
            let mut queue = Notices::default();
            let mut error = item(1, Error);
            error.level = level;
            queue.route(
                &settings,
                vec![error, item(2, Sleepy)],
                Instant::now(),
                |_| false,
                |_| panic!(),
            );
            let (selected, more) = queue.batch().unwrap();
            assert_eq!((selected.account_id, more), (winner, 1));
        }
    }

    #[test]
    fn brief_suppression_drops_the_queue_but_keeps_newer_alerts() {
        let mut queue = Notices::default();
        let now = Instant::now();
        let settings = Settings::default();
        for (id, delay) in [(1, 0), (2, 400)] {
            queue.route(
                &settings,
                vec![item(id, Error)],
                now + Duration::from_millis(delay),
                |_| false,
                |_| panic!(),
            );
        }
        queue.discard_through(now + Duration::from_millis(200));
        assert_eq!(queue.batch(), Some((item(2, Error), 0)));
    }

    #[test]
    fn successful_sprite_consumes_the_notice_even_after_it_ends() {
        for kind in [Sleepy, Wilted, Panic] {
            let mut notices = Notices::default();
            let mut s = Settings::default();
            let now = Instant::now();
            let mut plays = 0;
            notices.route(
                &s,
                vec![item(1, kind)],
                now,
                |_| false,
                |e| {
                    plays += 1;
                    assert_eq!(e.kind, kind);
                    true
                },
            );
            assert_eq!(plays, 1);
            assert!(notices.is_empty());
            notices.route(
                &s,
                vec![],
                now + Duration::from_secs(5),
                |_| panic!(),
                |_| panic!(),
            );
            assert!(notices.is_empty());
            notices.route(&s, vec![item(1, kind)], now, |_| false, |_| false);
            assert_eq!(notices.into_events().collect::<Vec<_>>(), [item(1, kind)]);

            let mut notices = Notices::default();
            s.alerts.character_enabled = false;
            notices.route(&s, vec![item(1, kind)], now, |_| false, |_| panic!());
            assert_eq!(notices.into_events().count(), 1);
            s.alerts.character_enabled = true;
            s.alerts.toast_enabled = false;
            let mut notices = Notices::default();
            notices.route(&s, vec![item(1, kind)], now, |_| false, |_| false);
            assert!(notices.is_empty());
        }
    }

    #[test]
    fn latest_state_priority_privacy_and_independent_text_fallback() {
        let s = Settings {
            privacy: true,
            ..Default::default()
        };
        let now = Instant::now();
        let mut notices = Notices::default();
        notices.route(
            &s,
            vec![
                item(1, Sleepy),
                item(2, Wilted),
                item(3, Panic),
                item(4, Error),
                item(5, Wilted),
                item(5, Recovered),
            ],
            now,
            |_| false,
            |e| {
                assert_eq!((e.account_id, e.kind), (2, Wilted));
                assert!(!e.title.contains("private") && !e.body.contains("private"));
                true
            },
        );
        let waiting: Vec<_> = notices.into_events().collect();
        assert!(
            waiting
                .iter()
                .all(|e| !e.title.contains("private") && !e.body.contains("private"))
        );
        assert_eq!(
            waiting.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [Sleepy, Panic, Error, Recovered]
        );
    }

    #[test]
    fn waiting_text_honors_replacement_mute_expiry_and_late_privacy() {
        let mut s = Settings::default();
        let mut notices = Notices::default();
        let now = Instant::now();
        notices.route(
            &s,
            vec![
                item(1, Sleepy),
                item(2, Panic),
                item(3, Wilted),
                item(4, Error),
            ],
            now,
            |_| false,
            |_| true,
        );
        notices.dismiss(Provider::Deepseek, 2);
        s.privacy = true;
        notices.route(
            &s,
            vec![item(1, Recovered)],
            now + Duration::from_secs(2),
            |_| false,
            |_| panic!(),
        );
        assert_eq!(notices.0.len(), 2);
        assert!(notices.0.iter().all(|(_, e)| !e.body.contains("private")));
        notices.route(&s, vec![], now + MAX_WAIT, |_| panic!(), |_| panic!());
        assert_eq!(notices.0.len(), 1);
        assert_eq!(notices.0[0].1.kind, Recovered);
        notices.retain_enabled(&Panel::default());
        assert!(notices.is_empty());
    }
}
