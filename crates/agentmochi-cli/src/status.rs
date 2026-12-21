//! `status --json`：绝对只读，不联网、不读取凭据、不启动进程。
//!
//! Claude 实时重读本地样本；Codex 不缓存，固定显示等待；余额与 GLM 读取
//! `refresh` 写入的按账号与服务隔离的最新快照，超过两个刷新周期标记 stale。

use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use std::path::Path;

use crate::{
    cache::{self, SnapshotStatus},
    claude::read_claude_quota,
    refresh::{EMPTY_HINT, load_config},
    report::{AccountReport, CommandError, Report, quota_metrics, unsupported_reason},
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
        Provider::Codex => AccountReport::new(account, "waiting", false, None, Vec::new()),
        Provider::Deepseek
        | Provider::Kimi
        | Provider::Openrouter
        | Provider::Glm
        | Provider::GithubCopilot => {
            match cache::read_snapshot(root, account.provider, account.id) {
                Some(snapshot) => {
                    let (status, stale) = match snapshot.status {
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
