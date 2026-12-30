//! `refresh` 命令：默认刷新全部启用账号，或只刷新指定账号。
//!
//! 四家 Key 服务（DeepSeek、Kimi、OpenRouter、智谱 GLM）统一处理：交互确认后
//! 获取按账号隔离的锁，在同一把锁内复查配置、解密凭据、发起一次固定地址请求
//! 并原子写回快照。查询失败会保存安全失败状态与旧成功时间/指标；取消不写。
//! Claude 只重读本地样本。未绑定的 Codex 不保存手动额度，遇到 429 会记录限流等待。

use agentmochi_adapters::Transport;
use agentmochi_core::{
    config::{Config, ConfigError, ConfigStore},
    model::{Account, Provider},
    settings::Language,
};
use std::path::Path;

use crate::{
    cache::provider_segment,
    claude::read_claude_quota,
    codex::{CodexConnectionFactory, run_codex_quota},
    coordination,
    copilot::{CopilotRuntimeFactory, SdkCopilotRuntime},
    query::{KeyIssue, KeyQueryContext, KeyQueryOutcome, QueryAuthorization, query_key_account},
    quota::QuotaError,
    records,
    report::{
        AccountReport, CommandError, Report, SafeMetric, codex_credits_metrics, quota_metrics,
        unsupported_reason,
    },
};

pub const EMPTY_HINT: &str = "未找到账号配置；运行 agentmochi providers 查看支持范围与接入方式";
pub const NO_ENABLED_HINT: &str =
    "没有启用的账号；运行 agentmochi providers 查看支持范围与接入方式";

pub const BOUND_RUNTIME_HINT: &str = "该账号已开启自动监控。请在设置 → 连接与授权中选择「立即刷新」，或运行 agentmochi status --json 查看快照";

/// CLI one-off queries use a caller-specified executable and have no bound
/// identity. Only the saved runtime may supply a monitored account's readings.
pub fn runtime_bound(root: &Path, account: &Account) -> bool {
    crate::monitor::runtime::supports(account.provider)
        && coordination::generation_for(root, account.provider, account.id).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshExit {
    Success,
    AllFailed,
    Partial,
}

impl RefreshExit {
    pub fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::AllFailed => 1,
            Self::Partial => 2,
        }
    }
}

#[derive(Debug)]
pub struct RefreshOutcome {
    pub report: Report,
    pub exit: RefreshExit,
}

/// 缺少配置文件视为空列表；其他读取/校验错误向上返回。
pub fn load_config(store: &ConfigStore) -> Result<Option<Config>, CommandError> {
    match store.load() {
        Ok(config) => Ok(Some(config)),
        Err(ConfigError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CommandError::Config(error)),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_refresh(
    root: &Path,
    store: &ConfigStore,
    target: Option<u64>,
    codex_exe: Option<&str>,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
    confirm_codex: &dyn Fn(&Account, &Path) -> bool,
    codex_factory: &dyn CodexConnectionFactory,
    now: &dyn Fn() -> i64,
) -> Result<RefreshOutcome, CommandError> {
    run_refresh_ext(
        root,
        store,
        target,
        codex_exe,
        None,
        transport,
        confirm,
        confirm_codex,
        &|_, _| false,
        codex_factory,
        &SdkCopilotRuntime,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_refresh_ext(
    root: &Path,
    store: &ConfigStore,
    target: Option<u64>,
    codex_exe: Option<&str>,
    copilot_runtime: Option<&str>,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
    confirm_codex: &dyn Fn(&Account, &Path) -> bool,
    confirm_copilot: &dyn Fn(&Account, &Path) -> bool,
    codex_factory: &dyn CodexConnectionFactory,
    copilot_factory: &dyn CopilotRuntimeFactory,
    now: &dyn Fn() -> i64,
) -> Result<RefreshOutcome, CommandError> {
    if codex_exe.is_some() && copilot_runtime.is_some() {
        return Err(CommandError::Usage(
            "--codex-exe 与 --copilot-runtime 不能同时使用",
        ));
    }
    let Some(config) = load_config(store)? else {
        eprintln!("{EMPTY_HINT}");
        return Ok(empty_outcome());
    };
    let targets = match target {
        Some(id) => {
            let account = config
                .accounts
                .iter()
                .find(|account| account.id == id)
                .ok_or(CommandError::AccountNotFound)?;
            if codex_exe.is_some() && account.provider != Provider::Codex {
                return Err(CommandError::Usage(
                    "该账号不是 Codex，不接受 --codex-exe；用法：agentmochi refresh [<账号 ID>] [--codex-exe <绝对 codex.exe 路径>]",
                ));
            }
            if copilot_runtime.is_some() && account.provider != Provider::GithubCopilot {
                return Err(CommandError::Usage(
                    "该账号不是 GitHub Copilot，不接受 --copilot-runtime；用法：agentmochi refresh [<账号 ID>] [--copilot-runtime <绝对 copilot-runtime.exe 路径>]",
                ));
            }
            vec![account.clone()]
        }
        None => {
            let enabled: Vec<Account> = config
                .accounts
                .iter()
                .filter(|account| account.enabled)
                .cloned()
                .collect();
            if enabled.is_empty() {
                eprintln!("{NO_ENABLED_HINT}");
                return Ok(empty_outcome());
            }
            enabled
        }
    };
    let mut reports = Vec::with_capacity(targets.len());
    let mut failed = 0usize;
    let arrived_ns = coordination::now_ns();
    for account in &targets {
        let (report, is_failure) = refresh_account(
            root,
            store,
            &config,
            account,
            codex_exe,
            copilot_runtime,
            transport,
            confirm,
            confirm_codex,
            confirm_copilot,
            codex_factory,
            copilot_factory,
            now,
            arrived_ns,
        );
        if is_failure {
            failed += 1;
        }
        let _ = crate::risk::process_account_alert_at(root, account, now(), false, false, false);
        reports.push(report);
    }
    let exit = if failed == 0 {
        RefreshExit::Success
    } else if failed == reports.len() {
        RefreshExit::AllFailed
    } else {
        RefreshExit::Partial
    };
    Ok(RefreshOutcome {
        report: Report::new(reports),
        exit,
    })
}

fn empty_outcome() -> RefreshOutcome {
    RefreshOutcome {
        report: Report::new(Vec::new()),
        exit: RefreshExit::Success,
    }
}

pub(crate) fn settings_changed_message(language: Language) -> &'static str {
    if language.is_en() {
        "Settings changed or could not be verified. Review the refresh again."
    } else {
        "设置已更改或无法核对，请重新确认刷新。"
    }
}

/// 已校验调用方（如托盘面板）的入口：直接使用传入的同一配置与账号，不重新选择账号。
///
/// 调用方须先确认 `account` 与 `config` 中同 ID 账号完整相同且启用。Claude 只重读
/// 本地样本，不需要传输；四家 Key 服务缺少传输时返回失败而不访问凭据或网络。
#[allow(clippy::too_many_arguments)]
pub(crate) fn refresh_validated_account(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    transport: Option<&dyn Transport>,
    authorization: QueryAuthorization<'_>,
    now: &dyn Fn() -> i64,
    arrived_ns: u64,
) -> (AccountReport, bool) {
    if !account.enabled
        || config
            .accounts
            .iter()
            .find(|candidate| candidate.id == account.id)
            != Some(account)
    {
        return (entry(account, "disabled", false, None, Vec::new()), true);
    }
    match account.provider {
        Provider::ClaudeCode => refresh_claude(root, store, config, account, now),
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter | Provider::Glm => {
            let Some(transport) = transport else {
                return (entry(account, "error", false, None, Vec::new()), true);
            };
            let outcome = query_key_account(KeyQueryContext {
                root,
                store,
                config,
                account,
                transport,
                authorization,
                now,
                arrived_ns,
            });
            // Only the interactive panel receives this fixed, transient explanation.
            // Do not include the response body or change the command's JSON output.
            let reason = match outcome.issue {
                Some(KeyIssue::SettingsChanged(display)) => Some(settings_changed_message(display)),
                Some(_) => {
                    let en = matches!(authorization, QueryAuthorization::Panel { language, .. } if language.is_en());
                    Some(crate::connections::key_state(&outcome).label(en))
                }
                None => None,
            };
            key_report(account, outcome, reason)
        }
        Provider::Codex | Provider::Cursor | Provider::GithubCopilot | Provider::Siliconflow => {
            let report = entry(account, "unsupported", false, None, Vec::new())
                .with_reason(unsupported_reason(account.provider));
            (report, true)
        }
    }
}

fn entry(
    account: &Account,
    status: &'static str,
    stale: bool,
    last_success_unix: Option<i64>,
    metrics: Vec<SafeMetric>,
) -> AccountReport {
    AccountReport::new(account, status, stale, last_success_unix, metrics)
}

#[allow(clippy::too_many_arguments)]
fn refresh_account(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    codex_exe: Option<&str>,
    copilot_runtime: Option<&str>,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
    confirm_codex: &dyn Fn(&Account, &Path) -> bool,
    confirm_copilot: &dyn Fn(&Account, &Path) -> bool,
    codex_factory: &dyn CodexConnectionFactory,
    copilot_factory: &dyn CopilotRuntimeFactory,
    now: &dyn Fn() -> i64,
    arrived_ns: u64,
) -> (AccountReport, bool) {
    if !account.enabled {
        eprintln!("账号 #{} 未启用，已跳过且未读取凭据", account.id);
        return (entry(account, "disabled", false, None, Vec::new()), true);
    }
    if runtime_bound(root, account) {
        eprintln!("账号 #{}：{BOUND_RUNTIME_HINT}", account.id);
        return (entry(account, "error", false, None, Vec::new()), true);
    }
    match account.provider {
        Provider::ClaudeCode => refresh_claude(root, store, config, account, now),
        Provider::Codex => {
            refresh_codex(store, account, codex_exe, confirm_codex, codex_factory, now)
        }
        Provider::GithubCopilot => match copilot_runtime {
            Some(path) => crate::copilot::refresh_account(
                root,
                store,
                config,
                account,
                path,
                copilot_factory,
                confirm_copilot,
                now,
                arrived_ns,
            ),
            None => {
                eprintln!(
                    "账号 #{} 是 GitHub Copilot；刷新需要 --copilot-runtime <绝对 copilot-runtime.exe 路径>",
                    account.id
                );
                (entry(account, "error", false, None, Vec::new()), true)
            }
        },
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter | Provider::Glm => {
            let outcome = query_key_account(KeyQueryContext {
                root,
                store,
                config,
                account,
                transport,
                authorization: QueryAuthorization::Manual(confirm),
                now,
                arrived_ns,
            });
            key_report(account, outcome, None)
        }
        Provider::Cursor | Provider::Siliconflow => {
            eprintln!(
                "账号 #{} 的服务 {} 暂不支持刷新",
                account.id,
                provider_segment(account.provider)
            );
            let report = entry(account, "unsupported", false, None, Vec::new())
                .with_reason(unsupported_reason(account.provider));
            (report, true)
        }
    }
}

fn refresh_claude(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    now: &dyn Fn() -> i64,
) -> (AccountReport, bool) {
    let auth_before = coordination::generation_for(root, account.provider, account.id);
    let started = now();
    match read_claude_quota(root, store, account.id, started) {
        Ok(mut output) => {
            let metrics = quota_metrics(&output.details);
            let recorded = now();
            if crate::claude::future_sample(&output, started, recorded) {
                output.status = "expired";
                output.stale = true;
            } else if matches!(store.load(), Ok(current) if current == *config)
                && coordination::generation_for(root, account.provider, account.id) == auth_before
            {
                if output.status == "ok"
                    && !output.stale
                    && let Some(observed) = output.observed_at_unix
                {
                    let _ = records::record_success_dedup(
                        root,
                        account.provider,
                        account.id,
                        observed,
                        recorded,
                        &metrics,
                    );
                } else if output.status == "expired" || output.stale {
                    records::record_diagnostic(
                        root,
                        account.provider,
                        account.id,
                        recorded,
                        agentmochi_core::history::DiagnosticOutcome::Error,
                    );
                }
            }
            (
                entry(
                    account,
                    output.status,
                    output.stale,
                    output.observed_at_unix,
                    metrics,
                ),
                false,
            )
        }
        Err(error) => {
            eprintln!("账号 #{} Claude 额度读取失败：{error}", account.id);
            let recorded = now();
            let config_ok = matches!(store.load(), Ok(current) if current == *config);
            let auth_ok =
                coordination::generation_for(root, account.provider, account.id) == auth_before;
            if config_ok && auth_ok {
                records::record_diagnostic(
                    root,
                    account.provider,
                    account.id,
                    recorded,
                    agentmochi_core::history::DiagnosticOutcome::Error,
                );
            }
            (entry(account, "error", false, None, Vec::new()), true)
        }
    }
}

fn refresh_codex(
    store: &ConfigStore,
    account: &Account,
    codex_exe: Option<&str>,
    confirm: &dyn Fn(&Account, &Path) -> bool,
    factory: &dyn CodexConnectionFactory,
    now: &dyn Fn() -> i64,
) -> (AccountReport, bool) {
    let Some(path) = codex_exe else {
        eprintln!(
            "账号 #{} 是 Codex；刷新需要 --codex-exe <绝对 codex.exe 路径>",
            account.id
        );
        return (entry(account, "error", false, None, Vec::new()), true);
    };
    match run_codex_quota(store, account.id, path, factory, confirm, now) {
        Ok(output) => {
            let mut metrics = quota_metrics(&output.details);
            metrics.extend(codex_credits_metrics(&output.credits));
            let failed = output.status != "ok";
            (
                entry(
                    account,
                    output.status,
                    output.stale,
                    output.observed_at_unix,
                    metrics,
                ),
                failed,
            )
        }
        Err(QuotaError::Cancelled) => {
            eprintln!("账号 #{} 已取消 Codex 刷新，未启动 app-server", account.id);
            (entry(account, "cancelled", false, None, Vec::new()), true)
        }
        Err(error) => {
            eprintln!("账号 #{} Codex 刷新失败：{error}", account.id);
            (entry(account, "error", false, None, Vec::new()), true)
        }
    }
}

fn key_report(
    account: &Account,
    outcome: KeyQueryOutcome,
    reason: Option<&'static str>,
) -> (AccountReport, bool) {
    let result = outcome.result;
    (
        entry(
            account,
            static_status(&result.status),
            result.stale,
            result.last_success_unix,
            result.metrics,
        )
        .with_reason(reason),
        outcome.failed,
    )
}

fn static_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "needs_auth" => "needs_auth",
        "cancelled" => "cancelled",
        "unsupported" => "unsupported",
        _ => "error",
    }
}
