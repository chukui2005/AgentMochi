//! A busy tray must not replay a chain of obsolete alerts after it wakes up.
use agentmochi_core::model::Provider;
use agentmochi_windows::UiEvent;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Same account bound as the persisted alert state. An item older than one
// presentation must never start another animation when a stalled UI wakes up.
const CAPACITY: usize = 256;
const LIFETIME: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Pending {
    entries: Mutex<Vec<(Instant, UiEvent)>>,
}

impl Pending {
    pub(super) fn push(&self, events: Vec<UiEvent>) {
        self.enqueue(events, Instant::now());
    }

    fn enqueue(&self, events: Vec<UiEvent>, now: Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        for event in events {
            entries.retain(|(_, old)| {
                old.account_id != event.account_id || old.provider != event.provider
            });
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
            .retain(|(_, event)| event.provider != provider || event.account_id != id);
    }

    pub(super) fn take(&self) -> Vec<UiEvent> {
        self.drain(Instant::now())
    }

    fn drain(&self, now: Instant) -> Vec<UiEvent> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .drain(..)
            .filter_map(|(created, event)| {
                (now.saturating_duration_since(created) < LIFETIME).then_some(event)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::{alerts::EventKind::*, settings::Language};

    fn event(id: u64, kind: agentmochi_core::alerts::EventKind) -> UiEvent {
        UiEvent {
            account_id: id,
            provider: Provider::Deepseek,
            kind,
            level: agentmochi_core::risk::RiskLevel::Warning,
            title: String::new(),
            body: String::new(),
            language: Language::ZhCn,
        }
    }

    #[test]
    fn recovery_replaces_queued_alert_and_mute_is_scoped() {
        let q = Pending::default();
        q.push(vec![event(2, Sleepy), event(3, Wilted), event(1, Panic)]);
        q.push(vec![event(2, Recovered), event(1, Error)]);
        q.dismiss(Provider::Deepseek, 3);
        q.dismiss(Provider::Kimi, 1);
        assert_eq!(q.take(), vec![event(2, Recovered), event(1, Error)]);
        assert!(q.take().is_empty());
    }

    #[test]
    fn suspended_ui_never_replays_expired_or_unbounded_events() {
        let q = Pending::default();
        let now = Instant::now();
        q.enqueue((1..=300).map(|i| event(i, Sleepy)).collect(), now);
        assert_eq!(q.entries.lock().unwrap().len(), CAPACITY);
        q.enqueue(vec![event(1, Wilted)], now + Duration::from_secs(2));
        assert_eq!(q.drain(now + LIFETIME), vec![event(1, Wilted)]);
    }
}
