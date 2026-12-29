//! A busy tray must not replay a chain of obsolete alerts after it wakes up.
use agentmochi_core::model::{Account, Provider};
use agentmochi_windows::AlertChange;
use std::sync::Mutex;
use std::time::Instant;

// The tray owns presentation deadlines. Even a late update can cancel a
// waiting notice, so forward the latest state and its original enqueue time.
const CAPACITY: usize = 256;

#[derive(Default)]
pub(super) struct Pending {
    entries: Mutex<Vec<(Instant, AlertChange)>>,
}

impl Pending {
    pub(super) fn observe(&self, root: &std::path::Path, account: &Account) {
        let created = Instant::now();
        let events = crate::risk::account_alert_changes(root, account);
        if !events.is_empty() {
            self.enqueue(events, created);
        }
    }

    fn enqueue(&self, events: Vec<AlertChange>, now: Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        for event in events {
            entries.retain(|(_, old)| old.account() != event.account());
            if entries.len() >= CAPACITY {
                entries.remove(0);
            }
            entries.push((now, event));
        }
    }

    pub(super) fn dismiss(&self, provider: Provider, id: u64) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(_, event)| event.account() != (provider, id));
    }

    pub(super) fn take(&self) -> Vec<(Instant, AlertChange)> {
        std::mem::take(&mut *self.entries.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::{alerts::EventKind::*, settings::Language};
    use std::time::Duration;

    fn event(id: u64, kind: agentmochi_core::alerts::EventKind) -> AlertChange {
        AlertChange::Show(agentmochi_windows::UiEvent {
            account_id: id,
            provider: Provider::Deepseek,
            kind,
            metric_key: "quota".into(),
            period_key: "week".into(),
            reset_at_unix: None,
            level: agentmochi_core::risk::RiskLevel::Warning,
            title: String::new(),
            body: String::new(),
            language: Language::ZhCn,
        })
    }

    #[test]
    fn recovery_replaces_queued_alert_and_mute_is_scoped() {
        let q = Pending::default();
        q.enqueue(
            vec![event(2, Sleepy), event(3, Wilted), event(1, Panic)],
            Instant::now(),
        );
        let now = Instant::now();
        q.enqueue(vec![event(2, Recovered), event(1, Error)], now);
        q.dismiss(Provider::Deepseek, 3);
        q.dismiss(Provider::Kimi, 1);
        assert_eq!(
            q.take(),
            vec![(now, event(2, Recovered)), (now, event(1, Error))]
        );
        assert!(q.take().is_empty());
    }

    #[test]
    fn original_times_and_silent_replacements_survive_the_drain() {
        let q = Pending::default();
        let start = Instant::now();
        let clear = AlertChange::Clear(Provider::Deepseek, 3);
        q.enqueue(
            vec![event(1, Panic), event(2, Error), event(3, Error)],
            start,
        );
        q.enqueue(vec![clear.clone()], start + Duration::from_millis(100));
        q.enqueue(vec![event(4, Sleepy)], start + Duration::from_millis(400));
        assert_eq!(
            q.take(),
            vec![
                (start, event(1, Panic)),
                (start, event(2, Error)),
                (start + Duration::from_millis(100), clear),
                (start + Duration::from_millis(400), event(4, Sleepy)),
            ]
        );
    }

    #[test]
    fn bounded_queue_preserves_only_the_latest_change_per_account() {
        let q = Pending::default();
        let now = Instant::now();
        q.enqueue((1..=300).map(|i| event(i, Sleepy)).collect(), now);
        assert_eq!(q.entries.lock().unwrap().len(), CAPACITY);
        let updated = now + Duration::from_secs(2);
        q.enqueue(vec![event(1, Wilted)], updated);
        let batch = q.take();
        assert_eq!(batch.len(), CAPACITY);
        assert_eq!(batch.last(), Some(&(updated, event(1, Wilted))));
        assert!(
            batch[..CAPACITY - 1]
                .iter()
                .all(|(at, event)| *at == now && event.account().1 > 1)
        );
    }
}
