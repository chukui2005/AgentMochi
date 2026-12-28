//! Only sanitized quota data and a provider-scoped digest leave a monitored runtime.
//! The caller owns the protected authorization, locking and scheduling.
use crate::{
    cache,
    coordination::QueryResult,
    report::{CliMetric, SafeMetric},
};
use agentmochi_core::model::Provider;
use ring::digest;

pub(crate) type Identity = [u8; 32];
pub(crate) type Reading = (QueryResult, Option<Identity>);

pub(crate) fn failed(status: &'static str) -> Reading {
    (
        QueryResult {
            status: status.to_owned(),
            stale: true,
            last_success_unix: None,
            metrics: Vec::new(),
        },
        None,
    )
}

/// The first observation may bind a newly authorized login. Require another
/// observation in the same process after reading quota to catch login changes.
pub(crate) struct LoginCheck {
    provider: Provider,
    expected: Option<Identity>,
    checks: u8,
}

impl LoginCheck {
    pub(crate) fn new(provider: Provider, expected: Option<Identity>) -> Self {
        Self {
            provider,
            expected,
            checks: 0,
        }
    }

    /// Scope is the optional ChatGPT workspace name or GitHub host. It never
    /// substitutes for a login, even if it is present on an anonymous account.
    pub(crate) fn matches(&mut self, user: Option<&str>, scope: Option<&str>) -> bool {
        let Some(user) = user else { return false };
        let scope = scope.unwrap_or_default();
        if user.is_empty()
            || user.chars().any(char::is_whitespace)
            || [user, scope]
                .iter()
                .any(|v| v.len() > 1024 || v.chars().any(char::is_control))
        {
            return false;
        }
        let mut digest = digest::Context::new(&digest::SHA256);
        for part in [
            "AgentMochi/runtime/v1",
            cache::provider_segment(self.provider),
            scope,
            user,
        ] {
            digest.update(part.as_bytes());
            digest.update(&[0]);
        }
        let mut fingerprint = [0; 32];
        fingerprint.copy_from_slice(digest.finish().as_ref());
        if self.expected.is_some_and(|saved| saved != fingerprint) {
            return false;
        }
        self.expected = Some(fingerprint);
        self.checks = self.checks.saturating_add(1);
        true
    }

    pub(crate) fn finish(self, mut metrics: Vec<SafeMetric>, observed: i64) -> Reading {
        if self.checks != 2 {
            return failed("identity_changed");
        }
        if observed < 0 || !cache::metrics_valid(self.provider, &metrics) {
            return failed("error");
        }
        // Some Copilot runtimes return the request timestamp as resetDate.
        // Keep explicit counts but never forecast using a nonfuture reset.
        for metric in &mut metrics {
            if let SafeMetric::Copilot(limit) = metric {
                limit.reset_at_unix = limit.reset_at_unix.filter(|reset| *reset > observed);
            }
        }
        // An expired subscription window cannot be replaced by add-on credits.
        // Keep partial rows for details only when a current reading exists.
        let has_windows = metrics
            .iter()
            .any(|metric| matches!(metric, SafeMetric::Cli(CliMetric::Quota { .. })));
        let usable = metrics.iter().any(|metric| match metric {
            SafeMetric::Copilot(limit) => {
                limit.unlimited
                    || limit.remaining_percentage.is_some()
                    || limit.used_requests.is_some()
            }
            SafeMetric::Cli(CliMetric::CodexCredits { .. }) if has_windows => false,
            _ => crate::summary::metric_value(metric, observed).is_some(),
        });
        if !usable {
            return failed("no_reading");
        }
        (
            QueryResult {
                status: "ok".into(),
                stale: false,
                last_success_unix: Some(observed),
                metrics,
            },
            self.expected,
        )
    }
}
