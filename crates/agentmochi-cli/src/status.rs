//! `status --json`：绝对只读，不联网、不读取凭据、不启动进程。
//!
//! Claude 重读本地样本，其余已支持的服务读取按账号隔离的最新快照。
//! Codex 仅读取已授权的自动监控快照，手动查询不会写入此处。

use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use std::path::Path;

use crate::{
    cache::{self, SnapshotStatus},
    claude::read_claude_quota,
    refresh::{EMPTY_HINT, load_config},
    report::{
        AccountReport, CliMetric, CommandError, Report, SafeMetric, quota_metrics,
        unsupported_reason,
    },
};

pub fn run_status(
    root: &Path,
    store: &ConfigStore,
    now: &dyn Fn() -> i64,
) -> Result<Report, CommandError> {
    let Some(config) = load_config(store)? else {
        eprintln!("{EMPTY_HINT}");
        return Ok(Report::new(Vec::new()));
    };
    if config.accounts.is_empty() {
        eprintln!("{EMPTY_HINT}");
        return Ok(Report::new(Vec::new()));
    }
    let now_unix = now();
    let mut accounts = Vec::with_capacity(config.accounts.len());
    for account in &config.accounts {
        accounts.push(status_account(root, store, &config, account, now_unix));
    }
    Ok(Report::new(accounts))
}

/// Mark each elapsed window independently. A valid longer window remains usable.
fn all_windows_expired(metrics: &mut [SafeMetric], now: i64) -> bool {
    let mut expired_any = false;
    let mut active = false;
    for metric in metrics {
        if let SafeMetric::Cli(CliMetric::Quota {
            reset_at_unix,
            expired,
            ..
        }) = metric
        {
            if *expired == Some(true) || reset_at_unix.is_some_and(|at| at <= now) {
                *expired = Some(true);
                expired_any = true;
            } else {
                active = true;
            }
        }
    }
    expired_any && !active
}

fn status_account(
    root: &Path,
    store: &ConfigStore,
    config: &agentmochi_core::config::Config,
    account: &Account,
    now_unix: i64,
) -> AccountReport {
    if !account.enabled {
        return AccountReport::new(account, "disabled", false, None, Vec::new());
    }
    match account.provider {
        Provider::ClaudeCode => match read_claude_quota(root, store, account.id, now_unix) {
            Ok(output) => AccountReport::new(
                account,
                output.status,
                output.stale,
                output.observed_at_unix,
                quota_metrics(&output.details),
            ),
            Err(_) => AccountReport::new(account, "error", false, None, Vec::new()),
        },
        Provider::Codex
        | Provider::Deepseek
        | Provider::Kimi
        | Provider::Openrouter
        | Provider::Glm
        | Provider::GithubCopilot => {
            match cache::read_snapshot(root, account.provider, account.id) {
                Some(mut snapshot) => {
                    let expired = account.provider == Provider::Codex
                        && all_windows_expired(&mut snapshot.metrics, now_unix);
                    let (status, stale) = match snapshot.status {
                        SnapshotStatus::Ok if expired => ("expired", true),
                        SnapshotStatus::Ok => (
                            "ok",
                            cache::is_stale(
                                snapshot.last_success_unix.unwrap_or(0),
                                config.refresh_seconds,
                                now_unix,
                            ),
                        ),
                        SnapshotStatus::Error => ("error", true),
                        SnapshotStatus::NeedsAuth => ("needs_auth", true),
                    };
                    AccountReport::new(
                        account,
                        status,
                        stale,
                        snapshot.last_success_unix,
                        snapshot.metrics,
                    )
                }
                None => AccountReport::new(account, "waiting", false, None, Vec::new()),
            }
        }
        Provider::Cursor | Provider::Siliconflow => {
            AccountReport::new(account, "unsupported", false, None, Vec::new())
                .with_reason(unsupported_reason(account.provider))
        }
    }
}
