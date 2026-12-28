//! The only paths handled here are inspected locally in the settings worker.
//! Tests share CLI authorization, locks, transports and account cache rules.
use crate::{codex, coordination, copilot, monitor, query, quota::now_unix, refresh, summary};
use agentmochi_adapters::HttpTransport;
use agentmochi_core::{
    config::{Config, ConfigStore},
    model::{Account, Provider},
};
use agentmochi_windows::connections::{Connector, Entry, Job, Report, State};
use std::{
    env,
    path::{Path, PathBuf},
    sync::Arc,
};

#[path = "local_discovery.rs"]
mod local_discovery;

#[cfg(windows)]
pub(crate) fn local_path(path: &Path) -> bool {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let mut components = path.components();
    if !path.is_absolute()
        || !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || components.any(|c| c == Component::ParentDir)
    {
        return false;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let root: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    // Fixed or removable only. Ignore mapped drives and UNC paths.
    matches!(
        unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) },
        2 | 3
    )
}
#[cfg(not(windows))]
pub(crate) fn local_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
}

fn bridge(exe: &Path, id: u64) -> Option<String> {
    let path = exe.to_str()?.replace('\\', "/");
    if path
        .chars()
        .any(|c| c.is_control() || "\"\u{60}$%!&|<>".contains(c))
    {
        return None;
    }
    let command = format!("\"{path}\" claude-bridge {id}");
    Some(serde_json::json!({"statusLine":{"type":"command","command":command}}).to_string())
}

fn inspect(root: &Path, store: &ConfigStore) -> Result<Report, State> {
    let config = refresh::load_config(store)
        .map_err(|_| State::Failed)?
        .unwrap_or_default();
    let auth = coordination::load_authorizations_strict(root).ok_or(State::Failed)?;
    let mut report = Report {
        interval: config.refresh_seconds,
        ..Report::default()
    };
    for account in config.accounts {
        let provider = account.provider;
        let monitoring = auth
            .iter()
            .any(|a| a.provider == provider && a.account_id == account.id);
        let target = query::key_plan(provider).map(|plan| plan.url().to_owned());
        let bridge = if provider == Provider::ClaudeCode {
            env::current_exe().ok().and_then(|p| bridge(&p, account.id))
        } else {
            None
        };
        let runtime_path = auth
            .iter()
            .find(|a| a.provider == provider && a.account_id == account.id)
            .and_then(|a| monitor::runtime::approved_path(root, a));
        report.entries.push(Entry {
            runtime_path,
            account,
            monitoring,
            target,
            bridge,
        });
    }
    Ok(report)
}

fn classify(status: &str) -> State {
    match status {
        "ok" => State::Success,
        "needs_auth" => State::Auth,
        "expired" => State::Expired,
        "waiting" => State::Waiting,
        "timeout" => State::Timeout,
        "network_error" => State::Network,
        "no_reading" => State::NoReading,
        "rate_limited" | "limited" => State::Limited,
        "cancelled" | "disabled" => State::Changed,
        "unsupported" => State::Unsupported,
        _ => State::Failed,
    }
}

fn codex_failure(error: crate::quota::QuotaError) -> State {
    use crate::{codex::CodexError as C, quota::QuotaError as Q};
    match error {
        Q::AccountNotFound | Q::Disabled | Q::Cancelled | Q::Codex(C::ContextChanged) => {
            State::Changed
        }
        Q::Codex(C::MonitoringActive) => State::RuntimeConflict,
        Q::Codex(C::RateLimited) => State::Limited,
        Q::Codex(C::AuthRequired | C::IdentityChanged) => State::Auth,
        Q::Codex(C::Timeout) => State::Timeout,
        Q::Codex(C::NoUsableData) => State::NoReading,
        Q::Codex(C::InvalidExePath | C::RelativeExePath | C::ExeNotFile | C::NotCodexExe) => {
            State::InvalidPath
        }
        _ => State::Failed,
    }
}

fn key_state(result: &query::KeyQueryOutcome) -> State {
    use query::KeyIssue;
    match result.issue {
        Some(KeyIssue::Credential) => State::Auth,
        Some(KeyIssue::Network) => State::Network,
        Some(KeyIssue::NoReading) => State::NoReading,
        Some(KeyIssue::Limited) => State::Limited,
        None if result.result.status == "ok" && result.result.stale => State::Expired,
        None => classify(&result.result.status),
    }
}

fn test(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    path: &str,
) -> Result<Option<String>, State> {
    let same = |a: &Account| a == account && a.enabled;
    let confirm = |a: &Account, p: &Path| same(a) && p == Path::new(path);
    let now = coordination::now_ns();
    let (report, failed) = match account.provider {
        Provider::Codex => {
            if !local_path(Path::new(path)) || codex::validate_codex_exe(path).is_err() {
                return Err(State::InvalidPath);
            }
            let result = codex::run_codex_quota(
                store,
                account.id,
                path,
                &codex::StdCodexFactory,
                &confirm,
                &now_unix,
            )
            .map_err(codex_failure)?;
            if result.status != "ok" {
                return Err(classify(result.status));
            }
            if !matches!(store.load(),Ok(c) if c==*config) {
                return Err(State::Changed);
            }
            return summary::encode_session(account, &result)
                .map(Some)
                .ok_or(State::Failed);
        }
        Provider::GithubCopilot => {
            if !local_path(Path::new(path)) || copilot::validate_runtime_path(path).is_err() {
                return Err(State::InvalidPath);
            }
            copilot::refresh_account(
                root,
                store,
                config,
                account,
                path,
                &copilot::SdkCopilotRuntime,
                &confirm,
                &now_unix,
                now,
            )
        }
        Provider::ClaudeCode => refresh::refresh_validated_account(
            root, store, config, account, None, &same, &now_unix, now,
        ),
        provider if query::key_plan(provider).is_some() => {
            let http = HttpTransport::new().map_err(|_| State::Failed)?;
            let outcome = query::query_key_account(query::KeyQueryContext {
                root,
                store,
                config,
                account,
                transport: &http,
                authorization: query::QueryAuthorization::Manual(&same),
                now: &now_unix,
                arrived_ns: now,
            });
            return match key_state(&outcome) {
                State::Success => Ok(None),
                state => Err(state),
            };
        }
        _ => return Err(State::Unsupported),
    };
    if failed || report.status != "ok" || report.stale {
        let state = classify(report.status);
        return Err(if state == State::Success {
            State::Expired
        } else {
            state
        });
    }
    Ok(None)
}

fn run(root: &Path, job: Job) -> Result<Report, State> {
    let store = ConfigStore::new(root);
    if matches!(job, Job::Inspect) {
        let mut report = inspect(root, &store)?;
        report.detected = local_discovery::inspect();
        return Ok(report);
    }
    let config = store.load().map_err(|_| State::Changed)?;
    let account = match &job {
        Job::Test(a, _)
        | Job::RefreshRuntime(a, _)
        | Job::Enable(a, _)
        | Job::EnableRuntime(a, _, _)
        | Job::Disable(a) => a,
        Job::Inspect => unreachable!(),
    };
    if !config.accounts.contains(account) || (!account.enabled && !matches!(job, Job::Disable(_))) {
        return Err(State::Changed);
    }
    let mut session = None;
    let state = match &job {
        Job::EnableRuntime(_, interval, path) => {
            if config.refresh_seconds != *interval {
                return Err(State::Changed);
            }
            monitor::runtime::enable(root, &store, &config, account, path.trim(), &now_unix)?;
            State::Enabled
        }
        Job::RefreshRuntime(_, path) => {
            let result =
                monitor::runtime::refresh_now(root, &store, &config, account, path, &now_unix)?;
            if result.status == "needs_auth" {
                State::RuntimeChanged
            } else {
                classify(&result.status)
            }
        }
        Job::Test(_, path) => {
            if monitor::runtime::supports(account.provider)
                && coordination::generation_for(root, account.provider, account.id).is_some()
            {
                return Err(State::RuntimeConflict);
            }
            session = test(root, &store, &config, account, path.trim())?;
            State::Success
        }
        Job::Enable(_, interval) => {
            if config.refresh_seconds != *interval {
                return Err(State::Changed);
            }
            let notice =
                monitor::monitor_notice(account, &config).map_err(|_| State::Unsupported)?;
            monitor::enable(
                root,
                &store,
                account.id,
                &|a, text| a == account && text == notice,
                &now_unix,
            )
            .map_err(|_| State::Changed)?;
            State::Enabled
        }
        Job::Disable(_) => {
            monitor::disable(root, &store, account.id).map_err(|_| State::Failed)?;
            State::Disabled
        }
        Job::Inspect => unreachable!(),
    };
    let mut result = inspect(root, &store)?;
    result.state = state;
    result.session = session;
    Ok(result)
}
pub fn service(root: PathBuf) -> Connector {
    Arc::new(move |job| run(&root, job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts, claude,
        quota::{CODEX_SOURCE, QuotaDetail, QuotaOutput},
    };
    use agentmochi_core::model::QuotaWindow;
    #[test]
    fn codex_reading_errors_keep_their_remedies() {
        use crate::{codex::CodexError as C, quota::QuotaError};
        for (err, status, expected) in [
            (C::RateLimited, "rate_limited", State::Limited),
            (C::Timeout, "timeout", State::Timeout),
            (C::NoUsableData, "no_reading", State::NoReading),
            (C::AuthRequired, "needs_auth", State::Auth),
        ] {
            assert_eq!(codex_failure(QuotaError::Codex(err)), expected);
            assert_eq!(classify(status), expected);
            assert_ne!(expected.label(false), expected.label(true));
        }
        assert_eq!(
            codex_failure(QuotaError::Codex(C::MonitoringActive)),
            State::RuntimeConflict
        );
    }

    #[cfg(windows)]
    #[test]
    fn deepseek_errors_are_specific_without_persisting_response_text() {
        use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
        struct Stub(u16);
        impl Transport for Stub {
            fn get(
                &self,
                request: &TransportRequest<'_>,
            ) -> Result<TransportResponse, TransportError> {
                assert_eq!(request.url(), "https://api.deepseek.com/user/balance");
                Ok(TransportResponse { status:self.0, retry_after_seconds:Some(60),
                    body:r#"{"balance_infos":[{"currency":"USD","granted_balance":"2"}],"message":"never-save"}"#.into() })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = ConfigStore::new(root);
        let account = accounts::add(root, &store, Provider::Deepseek, "offline", true).unwrap();
        let config = store.load().unwrap();
        let check = |transport: &dyn Transport| {
            let outcome = query::query_key_account(query::KeyQueryContext {
                root,
                store: &store,
                config: &config,
                account: &account,
                transport,
                authorization: query::QueryAuthorization::Manual(&|_| true),
                now: &|| 1000,
                arrived_ns: coordination::now_ns(),
            });
            assert!(outcome.failed && outcome.result.stale && outcome.result.metrics.is_empty());
            key_state(&outcome)
        };
        assert_eq!(check(&Stub(200)), State::Auth);
        agentmochi_core::credentials::AuthorizedCredential::request(root, &account, |_| true)
            .unwrap()
            .save(|| Ok("offline-placeholder".into()))
            .unwrap();
        assert_eq!(check(&Stub(401)), State::Auth);
        assert_eq!(check(&Stub(200)), State::NoReading);
        assert_eq!(check(&Stub(429)), State::Limited);
        assert_eq!(check(&Stub(200)), State::Limited);
        let path = root
            .join("snapshots/deepseek")
            .join(format!("{}.json", account.id));
        assert!(
            !std::fs::read_to_string(path)
                .unwrap()
                .contains("never-save")
        );
    }

    #[test]
    fn detection_is_bounded_and_never_runs_files() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        for name in [
            "codex.exe",
            "claude.cmd",
            "copilot.exe",
            "copilot-runtime.exe",
        ] {
            std::fs::write(path.join(name), b"not executable").unwrap()
        }
        let found = local_discovery::discover(
            [PathBuf::from("."), path.to_owned(), path.to_owned()].into_iter(),
            std::iter::empty(),
            std::iter::empty(),
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, Provider::Codex);
        assert_eq!(found[1].0, Provider::GithubCopilot);
        assert!(!local_path(Path::new(r"\\server\share\codex.exe")));
        assert!(!local_path(&path.join("../codex.exe")));
        assert!(bridge(Path::new("C:/path/$cmd.exe"), 42).is_none());
        let sample = bridge(Path::new("C:/Apps With Spaces/app.exe"), 42).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&sample).unwrap();
        assert_eq!(
            doc["statusLine"]["command"],
            "\"C:/Apps With Spaces/app.exe\" claude-bridge 42"
        );
    }
    #[test]
    fn local_test_and_background_consent_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = ConfigStore::new(root);
        let a = accounts::add(root, &store, Provider::ClaudeCode, "Demo", true).unwrap();
        let b = accounts::add(root, &store, Provider::Deepseek, "Work", true).unwrap();
        let report = inspect(root, &store).unwrap();
        assert!(report.entries[0].bridge.is_some());
        assert!(
            report.entries[1]
                .target
                .as_ref()
                .unwrap()
                .starts_with("https://")
        );
        assert_eq!(
            run(root, Job::Test(a.clone(), String::new())).err(),
            Some(State::Waiting)
        );
        let input =
            br#"{"rate_limits":{"five_hour":{"used_percentage":42,"resets_at":4000003600}}}"#;
        assert!(claude::bridge_sample(
            root,
            &store,
            a.id,
            &mut &input[..],
            now_unix()
        ));
        let ok = run(root, Job::Test(a.clone(), String::new())).unwrap();
        assert_eq!(ok.state, State::Success);
        assert!(ok.entries.iter().all(|e| !e.monitoring));
        assert_eq!(
            run(root, Job::Enable(a.clone(), ok.interval + 1)).err(),
            Some(State::Changed)
        );
        let on = run(root, Job::Enable(a.clone(), ok.interval)).unwrap();
        assert!(on.entries[0].monitoring && !on.entries[1].monitoring);
        let off = run(root, Job::Disable(a)).unwrap();
        assert!(!off.entries[0].monitoring);
        accounts::rename(&store, b.id, "Different").unwrap();
        assert_eq!(
            run(root, Job::Test(b.clone(), String::new())).err(),
            Some(State::Changed)
        );
        assert_eq!(
            run(root, Job::Enable(b, ok.interval)).err(),
            Some(State::Changed)
        );
        assert!(coordination::load_authorizations(root).is_empty());
    }
    #[test]
    fn codex_and_copilot_do_not_start_without_an_executable_or_persist_consent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = ConfigStore::new(root);
        for p in [Provider::Codex, Provider::GithubCopilot] {
            let a = accounts::add(root, &store, p, "Demo", true).unwrap();
            assert_eq!(
                run(root, Job::Test(a.clone(), "cmd.exe".into())).err(),
                Some(State::InvalidPath)
            );
            assert_eq!(
                run(root, Job::EnableRuntime(a.clone(), 180, "cmd.exe".into())).err(),
                Some(State::InvalidPath)
            );
            assert_eq!(
                run(root, Job::Enable(a, 180)).err(),
                Some(State::Unsupported)
            );
        }
        assert!(coordination::load_authorizations(root).is_empty());
    }
    #[test]
    fn codex_session_has_no_raw_reply_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let a = Account {
            id: 8,
            alias: "Local".into(),
            provider: Provider::Codex,
            enabled: true,
        };
        let window = QuotaWindow {
            limit_id: "codex".into(),
            duration_minutes: Some(300),
            reset_at_unix: Some(18000),
            used_percent: Some(25.into()),
        };
        let q = QuotaOutput::new(
            a.provider,
            a.id,
            &a.alias,
            "ok",
            CODEX_SOURCE,
            false,
            Some(1000),
            180,
            Some(1360),
            vec![QuotaDetail::new(window)],
            vec![],
        );
        let body = summary::encode_session(&a, &q).unwrap();
        assert!(!body.contains("exe"));
        assert!(!summary::accept_session(dir.path(), &body, 1360));
        assert!(!summary::accept_session(dir.path(), &body, 999));
        assert!(!summary::accept_session(
            dir.path(),
            &body.replace("codex", "deepseek"),
            1000
        ));
        assert!(summary::accept_session(dir.path(), &body, 1001));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
