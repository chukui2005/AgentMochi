//! One presentation per event. A shown sprite consumes its text fallback.
use super::{AlertChange, Panel, SUMMARY_POLL_MS, UiEvent, character_window};
use agentmochi_core::{
    model::Provider,
    scheduler::{Clock, SystemClock},
    settings::Settings,
};
use std::time::{Duration, Instant};

// A late update can still retract an older notice. Only an already admitted
// text fallback may wait an extra two polls behind a playing sprite.
const MAX_AGE: Duration = Duration::from_millis(character_window::DURATION_MS as u64);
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

fn fresh(event: &UiEvent, created: Instant, limit: Duration, now: Instant, unix_now: i64) -> bool {
    now.saturating_duration_since(created) < limit && !event.quota_expired_at(unix_now)
}

impl Notices {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn dismiss(&mut self, provider: Provider, id: u64) {
        self.0
            .retain(|(_, e)| (e.provider, e.account_id) != (provider, id));
    }

    pub fn retain_enabled(&mut self, panel: &Panel) {
        self.0.retain(|(_, e)| enabled(panel, e));
    }

    pub fn route(
        &mut self,
        settings: &Settings,
        changes: Vec<(Instant, AlertChange)>,
        now: Instant,
        suppressed_through: Option<Instant>,
        mut reconcile: impl FnMut(&AlertChange) -> bool,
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
        // Full screen may have started and ended between two polls. Use the
        // original timestamps for both incoming and already waiting notices.
        let unix_now = SystemClock.now_unix();
        let eligible = |created, limit, event: &UiEvent| {
            suppressed_through.is_none_or(|at| created > at)
                && fresh(event, created, limit, now, unix_now)
        };
        self.0.retain_mut(|(created, e)| {
            if !settings.alerts.toast_enabled || !eligible(*created, MAX_WAIT, e) {
                return false;
            }
            redact(e);
            true
        });

        let mut next: Vec<(Instant, UiEvent)> = Vec::with_capacity(changes.len());
        let mut selected: Option<usize> = None;
        let mut changes = changes.into_iter();
        while let Some((created, change)) = changes.next() {
            let (provider, id) = change.account();
            if changes
                .as_slice()
                .iter()
                .any(|(_, later)| later.account() == (provider, id))
            {
                continue;
            }
            self.dismiss(provider, id);
            let change = match change {
                AlertChange::Show(ref e) if !eligible(created, MAX_AGE, e) => {
                    AlertChange::Clear(provider, id)
                }
                other => other,
            };
            if reconcile(&change) {
                continue;
            }
            let AlertChange::Show(mut event) = change else {
                continue;
            };
            redact(&mut event);
            if settings.alerts.character_enabled
                && crate::event_shows_character(event.kind)
                && selected.is_none_or(|i| event.priority() > next[i].1.priority())
            {
                selected = Some(next.len());
            }
            next.push((created, event));
        }

        if let Some(i) = selected
            && play(next[i].1.clone())
        {
            next.remove(i);
        }
        if settings.alerts.toast_enabled {
            self.0.extend(next);
            self.0.drain(..self.0.len().saturating_sub(MAX_PENDING));
        }
    }

    /// Loading a sprite or rendering a card can cross a reset. Re-evaluate
    /// both the winner and the count, leaving other accounts available if
    /// the selected quota expires during the first paint.
    pub fn batch(&mut self, unix_now: i64) -> Option<(UiEvent, usize)> {
        let now = Instant::now();
        self.0
            .retain(|(at, event)| fresh(event, *at, MAX_WAIT, now, unix_now));
        let (index, _) = self
            .0
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, e))| e.priority())?;
        let (_, event) = self.0.remove(index);
        Some((event, self.0.len()))
    }

    #[cfg(test)]
    fn into_events(self) -> impl Iterator<Item = UiEvent> {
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

    impl Notices {
        fn samples(
            &mut self,
            settings: &Settings,
            events: Vec<UiEvent>,
            now: Instant,
            play: impl FnMut(UiEvent) -> bool,
        ) {
            self.route(
                settings,
                events
                    .into_iter()
                    .map(|e| (now, AlertChange::Show(e)))
                    .collect(),
                now,
                None,
                |_| false,
                play,
            );
        }
    }

    #[test]
    fn silent_recovery_invalidates_waiting_and_visible_errors() {
        let mut queue = Notices::default();
        let now = Instant::now();
        let settings = Settings::default();
        queue.samples(
            &settings,
            vec![item(1, Error), item(2, Error)],
            now,
            |_| panic!(),
        );
        let mut closed = vec![];
        queue.route(
            &settings,
            vec![
                (now, AlertChange::Show(item(1, Wilted))),
                (now, AlertChange::Clear(Provider::Deepseek, 1)),
            ],
            now,
            None,
            |change| {
                let AlertChange::Clear(p, id) = change else {
                    panic!()
                };
                closed.push((*p, *id));
                true
            },
            |_| panic!(),
        );
        assert_eq!(closed, [(Provider::Deepseek, 1)]);
        assert_eq!(queue.batch(0), Some((item(2, Error), 0)));
    }

    #[test]
    fn stalled_tray_keeps_invalidations_but_does_not_replay_late_warnings() {
        let start = Instant::now();
        let s = Settings::default();
        let mut queue = Notices::default();
        queue.samples(
            &s,
            vec![item(1, Error), item(2, Error), item(3, Error)],
            start,
            |_| false,
        );
        let shortly_after = start + Duration::from_millis(200);
        let mut closed = vec![];
        queue.route(
            &s,
            vec![
                (shortly_after, AlertChange::Clear(Provider::Deepseek, 1)),
                (shortly_after, AlertChange::Show(item(2, Panic))),
            ],
            start + MAX_AGE + Duration::from_millis(SUMMARY_POLL_MS as u64),
            None,
            |change| {
                assert!(matches!(change, AlertChange::Clear(..)));
                closed.push(change.account().1);
                true
            },
            |_| panic!("stale warning"),
        );
        assert_eq!(closed, [1, 2]);
        assert_eq!(queue.batch(0), Some((item(3, Error), 0)));
    }

    #[test]
    fn quota_reset_expires_waiting_and_incoming_alerts_without_a_new_sample() {
        let start = Instant::now();
        let s = Settings::default();
        let expired = UiEvent {
            reset_at_unix: Some(0),
            ..item(1, Sleepy)
        };
        let mut queue = Notices(vec![(start, expired.clone())]);
        queue.samples(
            &s,
            vec![UiEvent {
                account_id: 2,
                ..expired
            }],
            start,
            |_| panic!("expired sprite"),
        );
        assert!(queue.is_empty());
    }

    #[test]
    fn reset_during_first_paint_does_not_consume_other_accounts() {
        let reset = i64::MAX - 1;
        let expiring = UiEvent {
            reset_at_unix: Some(reset),
            ..item(1, Wilted)
        };
        let sign_in = UiEvent {
            level: RiskLevel::Emergency,
            ..item(2, Error)
        };
        for reached_text_paint in [false, true] {
            let mut queue = Notices::default();
            queue.samples(
                &Settings::default(),
                vec![expiring.clone(), sign_in.clone()],
                Instant::now(),
                |e| {
                    assert_eq!(e, expiring);
                    false
                },
            );
            if reached_text_paint {
                assert_eq!(queue.batch(reset - 1), Some((expiring.clone(), 1)));
            }
            assert_eq!(queue.batch(reset), Some((sign_in.clone(), 0)));
            assert!(queue.is_empty());
        }
    }

    #[test]
    fn batch_selects_the_most_urgent_and_counts_distinct_remaining_accounts() {
        let mut settings = Settings::default();
        settings.alerts.character_enabled = false;
        let mut queue = Notices::default();
        assert!(Notices::default().batch(0).is_none());
        queue.samples(
            &settings,
            vec![
                item(1, Wilted),
                item(2, Wilted),
                item(1, Recovered),
                item(3, Panic),
            ],
            Instant::now(),
            |_| panic!(),
        );
        assert_eq!(queue.batch(0), Some((item(2, Wilted), 2)));
    }

    #[test]
    fn failed_sign_in_outranks_a_regular_warning_but_a_network_error_does_not() {
        let mut settings = Settings::default();
        settings.alerts.character_enabled = false;
        for (level, winner) in [(RiskLevel::Emergency, 1), (RiskLevel::Warning, 2)] {
            let mut queue = Notices::default();
            let mut error = item(1, Error);
            error.level = level;
            queue.samples(
                &settings,
                vec![error, item(2, Sleepy)],
                Instant::now(),
                |_| panic!(),
            );
            let (selected, more) = queue.batch(0).unwrap();
            assert_eq!((selected.account_id, more), (winner, 1));
        }
    }

    #[test]
    fn brief_suppression_drops_the_queue_but_keeps_newer_alerts() {
        let mut queue = Notices::default();
        let now = Instant::now();
        let settings = Settings::default();
        queue.samples(&settings, vec![item(1, Error)], now, |_| panic!());
        queue.route(
            &settings,
            vec![
                (now, AlertChange::Show(item(2, Sleepy))),
                (now, AlertChange::Show(item(3, Error))),
                (
                    now + Duration::from_millis(400),
                    AlertChange::Show(item(4, Error)),
                ),
            ],
            now + Duration::from_millis(500),
            Some(now + Duration::from_millis(200)),
            |_| false,
            |_| panic!("suppressed sprite was played"),
        );
        assert_eq!(queue.batch(0), Some((item(4, Error), 0)));
    }

    #[test]
    fn successful_sprite_consumes_the_notice_even_after_it_ends() {
        for kind in [Sleepy, Wilted, Panic] {
            let mut notices = Notices::default();
            let mut s = Settings::default();
            let now = Instant::now();
            let mut plays = 0;
            notices.samples(&s, vec![item(1, kind)], now, |e| {
                plays += 1;
                assert_eq!(e.kind, kind);
                true
            });
            assert_eq!(plays, 1);
            assert!(notices.is_empty());
            notices.samples(&s, vec![], now + Duration::from_secs(5), |_| panic!());
            assert!(notices.is_empty());
            notices.samples(&s, vec![item(1, kind)], now, |_| false);
            assert_eq!(notices.into_events().collect::<Vec<_>>(), [item(1, kind)]);

            let mut notices = Notices::default();
            s.alerts.character_enabled = false;
            notices.samples(&s, vec![item(1, kind)], now, |_| panic!());
            assert_eq!(notices.into_events().count(), 1);
            s.alerts.character_enabled = true;
            s.alerts.toast_enabled = false;
            let mut notices = Notices::default();
            notices.samples(&s, vec![item(1, kind)], now, |_| false);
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
        notices.samples(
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
        notices.samples(
            &s,
            vec![
                item(1, Sleepy),
                item(2, Panic),
                item(3, Wilted),
                item(4, Error),
            ],
            now,
            |_| true,
        );
        notices.dismiss(Provider::Deepseek, 2);
        s.privacy = true;
        notices.samples(
            &s,
            vec![item(1, Recovered)],
            now + Duration::from_secs(2),
            |_| panic!(),
        );
        assert_eq!(notices.0.len(), 2);
        assert!(notices.0.iter().all(|(_, e)| !e.body.contains("private")));
        notices.samples(&s, vec![], now + MAX_WAIT, |_| panic!());
        assert_eq!(notices.0.len(), 1);
        assert_eq!(notices.0[0].1.kind, Recovered);
        notices.retain_enabled(&Panel::default());
        assert!(notices.is_empty());
    }
}
