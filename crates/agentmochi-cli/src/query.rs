//! 手动 refresh 与后台调度共用的查询路径。
//!
//! 同一账号的配置校验、授权代次检查、凭据解密、单次请求、快照写回与调度更新都在
//! 同一把账号锁内完成；并发调用先复用完成于本次开始之后的结果，再判断限流等待。
//! 授权与配置在提交前于监控短锁下复核，旧代次结果不写回任何数据。

use agentmochi_adapters::{
    BalanceError, Scope, Transport, TransportError,
    endpoint::{BalanceTarget, GLM_QUOTA_URL, endpoint},
    fetch_balance, fetch_glm_quota,
};
use agentmochi_core::{
    config::{Config, ConfigStore},
    credentials::{AuthorizedCredential, CredentialError},
    model::{Account, Provider},
    scheduler::{AccountSchedule, AttemptOutcome},
    settings::{Language, SettingsStore},
};
use std::path::Path;

use crate::{
    balance::target_notice,
    cache::{self, Snapshot, SnapshotStatus, WriteOutcome},
    coordination::{self, QueryResult},
    records,
    report::{SafeMetric, balance_metrics, glm_metrics},
};

pub(crate) enum KeyQuery {
    Balance(BalanceTarget),
    Glm,
}

pub(crate) struct KeyPlan {
    pub(crate) notice: String,
    pub(crate) url: &'static str,
    query: KeyQuery,
}

impl KeyPlan {
    pub(crate) fn english_scope(&self) -> &'static str {
        match &self.query {
            KeyQuery::Balance(target) => match target.scope {
                Scope::Account => "Account balance",
                Scope::Key => "API key limit",
            },
            KeyQuery::Glm => "Coding Plan quota",
        }
    }
}

impl KeyQuery {
    fn fetch(
        &self,
        transport: &dyn Transport,
        secret: &[u8],
    ) -> Result<Vec<SafeMetric>, BalanceError> {
        match self {
            Self::Balance(target) => fetch_balance(transport, target, secret)
                .map(|report| balance_metrics(report.metrics)),
            Self::Glm => {
                fetch_glm_quota(transport, secret).map(|report| glm_metrics(report.limits))
            }
        }
    }
}

pub(crate) fn key_plan(provider: Provider) -> Option<KeyPlan> {
    match provider {
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter => {
            let scope = Scope::default_for(provider)?;
            let target = BalanceTarget::new(provider, scope);
            let url = endpoint(&target).ok()?;
            Some(KeyPlan {
                notice: target_notice(&target),
                url,
                query: KeyQuery::Balance(target),
            })
        }
        Provider::Glm => Some(KeyPlan {
            notice: format!("将查询 智谱 GLM 的 Coding Plan 额度，固定地址 {GLM_QUOTA_URL}"),
            url: GLM_QUOTA_URL,
            query: KeyQuery::Glm,
        }),
        _ => None,
    }
}

/// 授权来源：手动刷新必须经过交互确认；后台必须绑定派发时的授权代次。
#[derive(Clone, Copy)]
pub enum QueryAuthorization<'a> {
    Manual(&'a dyn Fn(&Account) -> bool),
    /// Single-use desktop consent. The non-interactive settings check survives lock waits.
    Panel {
        confirm: &'a dyn Fn(&Account) -> bool,
        language: Language,
    },
    Background {
        generation: u64,
    },
}

/// The current UI language is returned for a cancellation notice, even if it changed.
pub(crate) fn check_panel_settings(root: &Path, expected: Language) -> Result<(), Language> {
    match SettingsStore::new(root).load() {
        Ok(s) if !s.privacy && s.language == expected => Ok(()),
        Ok(s) => Err(s.language),
        Err(_) => Err(expected),
    }
}

pub struct KeyQueryContext<'a> {
    pub root: &'a Path,
    pub store: &'a ConfigStore,
    pub config: &'a Config,
    pub account: &'a Account,
    pub transport: &'a dyn Transport,
    pub authorization: QueryAuthorization<'a>,
    pub now: &'a dyn Fn() -> i64,
    pub arrived_ns: u64,
}

pub struct KeyQueryOutcome {
    pub result: QueryResult,
    pub failed: bool,
    // Transient UI detail only. Keep the CLI, cache and shared marker schema stable.
    pub(crate) issue: Option<KeyIssue>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum KeyIssue {
    Credential,
    Forbidden,
    Rejected,
    Timeout,
    Limited,
    Network,
    NoReading,
    SettingsChanged(Language),
}

fn key_issue(error: &BalanceError) -> Option<KeyIssue> {
    Some(match error {
        BalanceError::InvalidSecret | BalanceError::Unauthorized => KeyIssue::Credential,
        BalanceError::Forbidden => KeyIssue::Forbidden,
        BalanceError::BusinessFailure { .. } => KeyIssue::Rejected,
        BalanceError::Transport(TransportError::Timeout) => KeyIssue::Timeout,
        BalanceError::Transport(TransportError::InvalidBody | TransportError::ResponseTooLarge) => {
            KeyIssue::NoReading
        }
        BalanceError::RateLimited { .. } => KeyIssue::Limited,
        BalanceError::Transport(_) => KeyIssue::Network,
        BalanceError::MalformedResponse | BalanceError::NoUsableData => KeyIssue::NoReading,
        _ => return None,
    })
}

impl KeyQueryOutcome {
    fn result(result: QueryResult) -> Self {
        let failed = result.status != "ok";
        Self {
            result,
            failed,
            issue: None,
        }
    }
}

/// 失败时保留旧成功时间与指标并标 stale。
pub fn failure_result(root: &Path, account: &Account, status: &str) -> QueryResult {
    failed_snapshot(
        cache::read_snapshot(root, account.provider, account.id),
        status,
    )
}

fn failed_snapshot(snapshot: Option<Snapshot>, status: &str) -> QueryResult {
    let (last_success_unix, metrics) = snapshot
        .map(|s| (s.last_success_unix, s.metrics))
        .unwrap_or_default();
    QueryResult {
        status: status.to_owned(),
        stale: true,
        last_success_unix,
        metrics,
    }
}

fn config_unchanged(store: &ConfigStore, expected: &Config) -> bool {
    matches!(store.load(), Ok(current) if current == *expected)
}

fn query_failure_status(error: &BalanceError) -> &'static str {
    match error {
        BalanceError::Unauthorized => "needs_auth",
        _ => "error",
    }
}

fn attempt_outcome(error: &BalanceError) -> AttemptOutcome {
    match error {
        BalanceError::RateLimited {
            retry_after_seconds,
        } => AttemptOutcome::RateLimited {
            retry_after_seconds: *retry_after_seconds,
        },
        BalanceError::Unauthorized => AttemptOutcome::AuthFailure,
        BalanceError::Transport(_) => AttemptOutcome::NetworkFailure,
        _ => AttemptOutcome::OtherFailure,
    }
}

pub(crate) fn jitter_for(account_id: u64, now: i64) -> u64 {
    let mut value = account_id.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (now as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 33;
    value = value.wrapping_mul(0xff51_afd7_ed55_8ccd);
    value ^ (value >> 33)
}

fn auth_state(root: &Path, account: &Account) -> Option<u64> {
    coordination::generation_for(root, account.provider, account.id)
}

fn schedule_for(root: &Path, account: &Account, config: &Config, now: i64) -> AccountSchedule {
    let mut schedule = coordination::load_schedule(root, account.provider, account.id)
        .unwrap_or_else(|| {
            AccountSchedule::new(
                auth_state(root, account).unwrap_or(0),
                config.refresh_seconds,
                now,
            )
        });
    schedule.set_refresh_seconds(config.refresh_seconds);
    schedule
}

fn record_success(
    root: &Path,
    account: &Account,
    config: &Config,
    expected_auth: Option<u64>,
    now: i64,
) {
    let mut schedule = schedule_for(root, account, config, now);
    schedule.generation = expected_auth.unwrap_or(0);
    schedule.record(now, AttemptOutcome::Success, 0);
    let _ = coordination::save_schedule(root, account.provider, account.id, &schedule);
}

fn record_failure(
    root: &Path,
    account: &Account,
    config: &Config,
    expected_auth: Option<u64>,
    now: i64,
    outcome: AttemptOutcome,
) {
    let mut schedule = schedule_for(root, account, config, now);
    schedule.generation = expected_auth.unwrap_or(0);
    schedule.record(now, outcome, jitter_for(account.id, now));
    let _ = coordination::save_schedule(root, account.provider, account.id, &schedule);
}

fn commit_guard(ctx: &KeyQueryContext<'_>, expected_auth: Option<u64>) -> Option<std::fs::File> {
    let guard = coordination::lock_monitor(ctx.root).ok()?;
    if auth_state(ctx.root, ctx.account) != expected_auth
        || !config_unchanged(ctx.store, ctx.config)
    {
        eprintln!(
            "账号 #{} 授权或配置已变化，已丢弃迟到结果且未写入任何数据",
            ctx.account.id
        );
        return None;
    }
    Some(guard)
}

fn write_marker(
    root: &Path,
    account: &Account,
    generation: u64,
    fingerprint: &str,
    result: &QueryResult,
) {
    let _ = coordination::write_result(
        root,
        account.provider,
        account.id,
        generation,
        fingerprint,
        result,
    );
}

pub fn query_key_account(ctx: KeyQueryContext<'_>) -> KeyQueryOutcome {
    let account = ctx.account;
    let background = matches!(ctx.authorization, QueryAuthorization::Background { .. });
    // 入口严格校验：账号必须启用且与当前配置中的账号完全一致，否则不访问凭据或网络。
    if !account.enabled
        || ctx
            .config
            .accounts
            .iter()
            .find(|item| item.id == account.id)
            != Some(account)
    {
        if !background {
            eprintln!(
                "账号 #{} 未启用或与当前配置不一致，未读取凭据且未发起请求",
                account.id
            );
        }
        return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
    }
    let Some(plan) = key_plan(account.provider) else {
        if !background {
            eprintln!("账号 #{} 的服务暂不支持刷新", account.id);
        }
        return KeyQueryOutcome::result(failure_result(ctx.root, account, "unsupported"));
    };
    if !background {
        eprintln!("{}", plan.notice);
    }
    let expected_auth = auth_state(ctx.root, account);
    if let QueryAuthorization::Background { generation } = ctx.authorization
        && expected_auth != Some(generation)
    {
        eprintln!(
            "账号 #{} 监控授权已撤销或代次已变化，未读取凭据且未发起请求",
            account.id
        );
        return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
    }
    // 手动确认在获取账号锁前完成；后台不使用自动确认，稍后按授权代次显式校验。
    let credential = match ctx.authorization {
        QueryAuthorization::Manual(confirm) | QueryAuthorization::Panel { confirm, .. } => {
            match AuthorizedCredential::request(ctx.root, account, |a| confirm(a)) {
                Ok(credential) => Some(credential),
                Err(CredentialError::Cancelled) => {
                    eprintln!("账号 #{} 已取消，未读取凭据，未发起请求", account.id);
                    return KeyQueryOutcome::result(failure_result(ctx.root, account, "cancelled"));
                }
                Err(error) => {
                    eprintln!("账号 #{} 无法授权本机凭据：{error}", account.id);
                    return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
                }
            }
        }
        QueryAuthorization::Background { .. } => None,
    };
    let _lock = match cache::lock_account(ctx.root, account.provider, account.id) {
        Ok(lock) => lock,
        Err(_) => {
            eprintln!("账号 #{} 无法获取本地快照锁", account.id);
            return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
        }
    };
    // 等待账号锁期间若授权被撤销或代次变化，先拒绝再读取凭据。
    if auth_state(ctx.root, account) != expected_auth {
        eprintln!(
            "账号 #{} 监控授权在等待锁期间已撤销或变更，未读取凭据且未发起请求",
            account.id
        );
        return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
    }
    let credential = match credential {
        Some(credential) => credential,
        None => {
            let generation = expected_auth.unwrap_or(0);
            match AuthorizedCredential::request(ctx.root, account, |a| {
                a.enabled
                    && a.provider == account.provider
                    && a.id == account.id
                    && auth_state(ctx.root, a) == Some(generation)
            }) {
                Ok(credential) => credential,
                Err(error) => {
                    eprintln!(
                        "账号 #{} 后台授权校验失败：{error}，未读取凭据且未发起请求",
                        account.id
                    );
                    return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
                }
            }
        }
    };
    let fingerprint = coordination::config_fingerprint(ctx.config);
    let generation = expected_auth.unwrap_or(0);
    // 先检查共享标记：并发调用（含已授权账号）共享同一成功或失败结果。
    if let Some(result) = coordination::reusable_result(
        ctx.root,
        account.provider,
        account.id,
        generation,
        &fingerprint,
        ctx.arrived_ns,
    ) && config_unchanged(ctx.store, ctx.config)
        && auth_state(ctx.root, account) == expected_auth
    {
        return KeyQueryOutcome::result(result);
    }
    // 再做调度与限流判断。429 等待按账号持久化，手动与后台都不能绕过。
    let now_before = (ctx.now)();
    let schedule =
        coordination::load_schedule(ctx.root, account.provider, account.id).map(|mut s| {
            s.set_refresh_seconds(ctx.config.refresh_seconds);
            s
        });
    if background {
        if schedule.as_ref().is_some_and(|s| !s.is_due(now_before)) {
            return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
        }
    } else if let Some(wait) = schedule
        .as_ref()
        .and_then(|s| s.manual_rate_limit_wait(now_before))
    {
        eprintln!(
            "账号 #{} 限流等待中（还需 {wait} 秒），未读取凭据且未发起请求",
            account.id
        );
        let mut outcome = KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
        outcome.issue = Some(KeyIssue::Limited);
        return outcome;
    }
    if !config_unchanged(ctx.store, ctx.config) {
        eprintln!(
            "账号 #{} 配置已变化，未读取凭据、未发起请求且未写入快照",
            account.id
        );
        return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
    }
    if auth_state(ctx.root, account) != expected_auth {
        eprintln!(
            "账号 #{} 监控授权已变化，未读取凭据且未发起请求",
            account.id
        );
        return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
    }
    let existing = cache::read_snapshot(ctx.root, account.provider, account.id);
    // lock_account can wait behind an unrelated client or a scheduled refresh.
    // Recheck after the wait and immediately before reading the sealed credential.
    // This must not re-run an interactive CLI confirmation.
    if let QueryAuthorization::Panel { language, .. } = ctx.authorization
        && let Err(display) = check_panel_settings(ctx.root, language)
    {
        let mut cancelled = KeyQueryOutcome::result(failed_snapshot(existing, "cancelled"));
        cancelled.issue = Some(KeyIssue::SettingsChanged(display));
        return cancelled;
    }
    let outcome = credential.with_secret(|secret| plan.query.fetch(ctx.transport, secret));
    let completed_now = (ctx.now)();
    let issue = match &outcome {
        Err(_) => Some(KeyIssue::Credential),
        Ok(Err(error)) => key_issue(error),
        Ok(Ok(_)) => None,
    };
    let (failure_status, new_metrics, schedule_outcome) = match outcome {
        Err(error) => {
            eprintln!("账号 #{} 本机凭据不可用：{error}", account.id);
            (Some("error"), None, Some(AttemptOutcome::OtherFailure))
        }
        Ok(Err(error)) => {
            eprintln!("账号 #{} 查询失败：{error}", account.id);
            (
                Some(query_failure_status(&error)),
                None,
                Some(attempt_outcome(&error)),
            )
        }
        Ok(Ok(metrics)) => (None, Some(metrics), None),
    };
    if let Some(metrics) = new_metrics {
        let Some(_guard) = commit_guard(&ctx, expected_auth) else {
            return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
        };
        let snapshot = Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(completed_now),
            last_attempt_unix: completed_now,
            metrics: metrics.clone(),
        };
        match cache::write_snapshot_locked(
            ctx.store,
            ctx.root,
            ctx.config,
            account.provider,
            account.id,
            snapshot,
        ) {
            Ok(WriteOutcome::Written) => {
                record_success(ctx.root, account, ctx.config, expected_auth, completed_now);
                let _ = records::record_success(
                    ctx.root,
                    account.provider,
                    account.id,
                    completed_now,
                    completed_now,
                    &metrics,
                );
                let result = QueryResult {
                    status: "ok".to_owned(),
                    stale: false,
                    last_success_unix: Some(completed_now),
                    metrics,
                };
                write_marker(ctx.root, account, generation, &fingerprint, &result);
                KeyQueryOutcome::result(result)
            }
            Ok(WriteOutcome::ConfigChanged) => {
                eprintln!(
                    "账号 #{} 配置在刷新期间发生变化，已丢弃迟到结果且未写入快照",
                    account.id
                );
                KeyQueryOutcome::result(failure_result(ctx.root, account, "error"))
            }
            Err(_) => {
                eprintln!("账号 #{} 无法写入本地快照", account.id);
                records::record_diagnostic(
                    ctx.root,
                    account.provider,
                    account.id,
                    completed_now,
                    agentmochi_core::history::DiagnosticOutcome::Error,
                );
                KeyQueryOutcome::result(failure_result(ctx.root, account, "error"))
            }
        }
    } else {
        let status = failure_status.unwrap_or("error");
        let Some(_guard) = commit_guard(&ctx, expected_auth) else {
            return KeyQueryOutcome::result(failure_result(ctx.root, account, "error"));
        };
        let old_success = existing
            .as_ref()
            .and_then(|snapshot| snapshot.last_success_unix);
        let old_metrics = existing
            .as_ref()
            .map(|snapshot| snapshot.metrics.clone())
            .unwrap_or_default();
        let snapshot = Snapshot {
            status: if status == "needs_auth" {
                SnapshotStatus::NeedsAuth
            } else {
                SnapshotStatus::Error
            },
            last_success_unix: old_success,
            last_attempt_unix: completed_now,
            metrics: old_metrics.clone(),
        };
        let mut committed = true;
        match cache::write_snapshot_locked(
            ctx.store,
            ctx.root,
            ctx.config,
            account.provider,
            account.id,
            snapshot,
        ) {
            Ok(WriteOutcome::Written) => {}
            Ok(WriteOutcome::ConfigChanged) => {
                eprintln!(
                    "账号 #{} 配置在刷新期间发生变化，未记录失败状态",
                    account.id
                );
                committed = false;
            }
            Err(_) => eprintln!("账号 #{} 无法写入失败状态快照", account.id),
        }
        let result = QueryResult {
            status: status.to_owned(),
            stale: true,
            last_success_unix: old_success,
            metrics: old_metrics,
        };
        if committed {
            record_failure(
                ctx.root,
                account,
                ctx.config,
                expected_auth,
                completed_now,
                schedule_outcome.unwrap_or(AttemptOutcome::OtherFailure),
            );
            let diagnostic = schedule_outcome
                .map(records::diagnostic_outcome)
                .unwrap_or_else(|| {
                    if status == "needs_auth" {
                        agentmochi_core::history::DiagnosticOutcome::NeedsAuth
                    } else {
                        agentmochi_core::history::DiagnosticOutcome::Error
                    }
                });
            records::record_diagnostic(
                ctx.root,
                account.provider,
                account.id,
                completed_now,
                diagnostic,
            );
            write_marker(ctx.root, account, generation, &fingerprint, &result);
        }
        let mut outcome = KeyQueryOutcome::result(result);
        if committed {
            outcome.issue = issue;
        }
        outcome
    }
}
