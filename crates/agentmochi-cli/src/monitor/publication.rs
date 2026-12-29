//! Publish a menu checkmark only after the summary reader has observed the
//! last completed privacy write. Never wait for disk I/O under the snapshot lock.
use super::{Action, TraySnapshot};
use std::sync::RwLock;

pub(super) fn edits_privacy(action: &Action) -> bool {
    matches!(action, Action::SetPrivacy { .. })
        || matches!(action, Action::ApplySettings(form) if form.requested_privacy().is_some())
}

pub(super) struct Publication {
    pub view: TraySnapshot,
    submitted: u64,
    finished: u64,
    published: Option<u64>,
}

impl Publication {
    pub fn new(view: TraySnapshot) -> Self {
        Self {
            view,
            submitted: 0,
            finished: 0,
            published: None,
        }
    }

    pub fn queued(&mut self) {
        self.submitted += 1;
    }

    pub fn completed(&mut self) {
        self.finished += 1;
    }

    pub fn menu_privacy(&self) -> Option<bool> {
        (self.published == Some(self.submitted)).then_some(self.view.settings.privacy)
    }

    /// Read outside the lock, skipping work if a save is underway. Discard
    /// results that raced with another save, including a failed attempt.
    pub fn refresh(state: &RwLock<Self>, build: impl FnOnce() -> TraySnapshot) -> Option<bool> {
        let revision = {
            let state = state.read().unwrap_or_else(|e| e.into_inner());
            if state.submitted != state.finished {
                return None;
            }
            state.finished
        };
        // Declare the guard last so we unlock before dropping either snapshot.
        let mut next = build();
        let mut state = state.write().unwrap_or_else(|e| e.into_inner());
        if revision != state.submitted {
            return None;
        }
        let changed = state.menu_privacy() != Some(next.settings.privacy);
        state.published = Some(revision);
        std::mem::swap(&mut state.view, &mut next);
        Some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(private: bool) -> TraySnapshot {
        TraySnapshot {
            panel: Default::default(),
            settings: agentmochi_core::settings::Settings {
                privacy: private,
                ..Default::default()
            },
            refresh_seconds: 180,
        }
    }

    #[test]
    fn menu_waits_for_success_failure_and_overlapping_work() {
        let p = RwLock::new(Publication::new(view(false)));
        let menu = || p.read().unwrap().menu_privacy();
        let refresh = |value| Publication::refresh(&p, || view(value));
        assert_eq!(menu(), None);
        assert_eq!(refresh(true), Some(true));
        assert_eq!(menu(), Some(true));
        let stale = Publication::refresh(&p, || {
            let mut state = p.write().unwrap();
            state.queued();
            assert_eq!(state.menu_privacy(), None);
            state.completed();
            view(true)
        });
        assert_eq!(stale, None);
        assert_eq!(menu(), None);
        assert_eq!(refresh(false), Some(true));
        assert_eq!(menu(), Some(false));
        {
            let mut state = p.write().unwrap();
            state.queued();
            state.queued();
            state.completed();
        }
        assert_eq!(
            Publication::refresh(&p, || panic!("read during a pending save")),
            None
        );
        assert_eq!(menu(), None);
        p.write().unwrap().completed();
        assert_eq!(refresh(true), Some(true));
        assert_eq!(menu(), Some(true));
        assert_eq!(refresh(true), Some(false));
        assert_eq!(refresh(false), Some(true));
        assert_eq!(menu(), Some(false));
    }
}
