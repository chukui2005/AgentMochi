//! Project only the validity of existing observations into the settings pipe.
//! There is no discovery, account lookup, refresh, credential or usage request here.
use crate::{
    coordination::load_authorizations,
    report::{CliMetric, SafeMetric},
    summary::{LocalAccount, LocalData, metric_value},
};
use agentmochi_core::{
    model::Provider,
    sprites::{Links, Pack},
    summary::DataState,
};
use std::path::Path;

fn expiration(l: &LocalAccount, now: i64, refresh: u32, session: i64) -> Option<i64> {
    let obs = &l.observation;
    let at = obs.last_success_unix?;
    if !l.account.enabled
        || obs.account_id != l.account.id
        || obs.provider != l.account.provider
        || obs.state != DataState::Ok
        || obs.values.is_empty()
        || at > now
        || at <= 0
    {
        return None;
    }
    // Summary considers a reading stale *after* two intervals.
    let deadline = at.saturating_add(2 * i64::from(refresh)).saturating_add(1);
    let cutoff = match (obs.provider, &l.data) {
        (Provider::ClaudeCode, LocalData::Claude(sample)) if sample.account_id == l.account.id => {
            sample
                .windows
                .iter()
                .filter(|w| w.remaining_percent().is_some())
                .map(|w| w.reset_at_unix.unwrap_or(deadline))
                .max()?
        }
        (Provider::Codex, LocalData::Snapshot(s)) => {
            let last = s
                .metrics
                .iter()
                .filter(|m| metric_value(m, now).is_some())
                .filter_map(|m| match m {
                    SafeMetric::Cli(CliMetric::Quota { reset_at_unix, .. }) => {
                        Some(reset_at_unix.unwrap_or(session))
                    }
                    SafeMetric::Cli(CliMetric::CodexCredits { .. }) => Some(session),
                    _ => None,
                })
                .max()?;
            session.min(last)
        }
        (Provider::Deepseek | Provider::Kimi, LocalData::Snapshot(s))
            if s.metrics
                .iter()
                .any(|m| matches!(m, SafeMetric::Balance(_)) && metric_value(m, now).is_some()) =>
        {
            deadline
        }
        _ => return None,
    };
    let until = deadline.min(cutoff);
    (until > now).then_some(until)
}

pub(crate) fn collect(
    root: &Path,
    locals: &[LocalAccount],
    now: i64,
    refresh: u32,
    session: i64,
) -> Links {
    let mut links = Links::default();
    let mut monitors = None;
    for local in locals.iter().filter(|l| l.account.enabled) {
        let provider = local.account.provider;
        let Some(p) = Pack::for_provider(provider) else {
            continue;
        };
        if p == Pack::Grok {
            continue;
        }
        let link = &mut links.0[p as usize];
        link.configured = true;
        let Some(until) = expiration(local, now, refresh, session) else {
            continue;
        };
        link.multiple |= link.until > now;
        link.until = link.until.max(until);
        // Read only the bounded local authorization flags, once and only when
        // a valid observation needs a monitoring label. No secret store access.
        if provider != Provider::Codex
            && monitors
                .get_or_insert_with(|| load_authorizations(root))
                .iter()
                .any(|e| e.provider == provider && e.account_id == local.account.id)
        {
            link.monitored_until = link.monitored_until.max(until);
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cache::{Snapshot, SnapshotStatus},
        claude::ClaudeSample,
    };
    use agentmochi_adapters::Decimal;
    use agentmochi_core::{
        model::{Account, QuotaWindow},
        summary::{AccountObservation, Value},
    };

    fn sample(provider: Provider, id: u64) -> LocalAccount {
        let updated = 500;
        let amount = Decimal::from(42);
        let window = QuotaWindow {
            limit_id: "five_hour".into(),
            duration_minutes: Some(300),
            reset_at_unix: Some(650),
            used_percent: Some(amount),
        };
        let data = match provider {
            Provider::ClaudeCode => LocalData::Claude(ClaudeSample {
                schema_version: 1,
                account_id: id,
                observed_at_unix: updated,
                windows: vec![window],
            }),
            Provider::Codex => LocalData::Snapshot(Snapshot {
                status: SnapshotStatus::Ok,
                last_success_unix: Some(updated),
                last_attempt_unix: updated,
                metrics: vec![SafeMetric::Cli(CliMetric::Quota {
                    limit_id: "five_hour".into(),
                    duration_minutes: Some(300),
                    reset_at_unix: Some(610),
                    used_percent: Some(amount),
                    remaining_percent: None,
                    expired: None,
                })],
            }),
            _ => LocalData::None,
        };
        LocalAccount {
            account: Account {
                provider,
                id,
                alias: "Private example".into(),
                enabled: true,
            },
            data,
            observation: AccountObservation {
                provider,
                account_id: id,
                state: DataState::Ok,
                values: vec![Value::Percent(amount)],
                last_success_unix: Some(updated),
            },
        }
    }

    #[test]
    fn two_claude_accounts_and_one_short_codex_session_give_two_anonymous_candidates() {
        let root = tempfile::tempdir().unwrap();
        let mut locals = [
            sample(Provider::ClaudeCode, 11),
            sample(Provider::ClaudeCode, 12),
            sample(Provider::Codex, 13),
        ];
        let links = collect(root.path(), &locals, 510, 120, 550);
        assert_eq!(
            Pack::ALL
                .into_iter()
                .filter(|&p| links.active(p, 510))
                .collect::<Vec<_>>(),
            [Pack::Claude, Pack::ChatGpt]
        );
        assert!(links.0[0].multiple);
        assert!(!links.active(Pack::ChatGpt, 550));
        assert!(!links.active(Pack::Claude, 650));
        assert_eq!(collect(root.path(), &locals, 510, 120, 750).0[1].until, 610);
        let wire = serde_json::to_string(&links).unwrap();
        for key in [
            "Private", "alias", "account", "balance", "42", "token", "path",
        ] {
            assert!(!wire.contains(key));
        }
        locals[0].account.enabled = false;
        let links = collect(root.path(), &locals, 510, 120, 0);
        assert!(!links.0[0].multiple);
        assert!(links.active(Pack::Claude, 510));
        assert!(!links.active(Pack::ChatGpt, 510));
        locals[1].observation.state = DataState::AuthFailed;
        assert!(!collect(root.path(), &locals, 510, 120, 0).active(Pack::Claude, 510));
        assert!(root.path().read_dir().unwrap().next().is_none());
    }
    #[test]
    fn disabled_expired_waiting_detected_only_and_unmapped_never_count() {
        let root = tempfile::tempdir().unwrap();
        let mut locals = Provider::ALL.map(|p| sample(p, 1));
        locals[0].data = LocalData::None;
        locals[1].account.enabled = false;
        let links = collect(root.path(), &locals, 550, 100, 600);
        assert!(!Pack::ALL.into_iter().any(|p| links.active(p, 550)));
        let mut c = sample(Provider::ClaudeCode, 2);
        assert_eq!(expiration(&c, 601, 50, 0), None);
        assert_eq!(expiration(&c, 499, 50, 0), None);
        c.observation.state = DataState::Stale;
        assert_eq!(expiration(&c, 501, 50, 0), None);
        c.observation.state = DataState::Ok;
        c.observation.values.clear();
        assert_eq!(expiration(&c, 501, 50, 0), None);
    }
}
