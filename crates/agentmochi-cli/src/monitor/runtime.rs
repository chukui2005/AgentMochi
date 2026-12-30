//! Explicit background grants for local, already signed-in runtimes.
//! The settings confirmation owns enrollment. Neither PATH discovery nor
//! a successful one-off test authorizes a later background process.
use super::*;
use crate::{
    codex_oauth, codex_package,
    local_program::{VerificationError, local_path},
    runtime_reading::{Identity, Reading, failed},
};
use agentmochi_core::config::ConfigWriter;
use agentmochi_windows::connections::{ApprovedRuntime, RuntimeSource, State};
use ring::digest;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
};

pub(crate) fn supports(provider: Provider) -> bool {
    matches!(provider, Provider::Codex | Provider::GithubCopilot)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    path: String,
    executable: [u8; 32],
    identity: Identity,
}

// Existing protected program records have no tag. The two exact, disjoint
// shapes prevent an executable path from ever authorizing an OAuth read.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Grant {
    Program(Binding),
    CodexOAuth(codex_oauth::Binding),
}

fn binding_path(root: &Path, id: u64) -> PathBuf {
    root.join("monitor")
        .join("runtimes")
        .join(format!("{id}.bin"))
}

const MAX_BINDING: u64 = 32 * 1024;

#[cfg(windows)]
fn seal(auth: &Authorization, binding: &Grant) -> Option<Vec<u8>> {
    agentmochi_core::credentials::seal_runtime(
        &serde_json::to_vec(auth).ok()?,
        &serde_json::to_vec(binding).ok()?,
    )
    .ok()
    .filter(|bytes| bytes.len() as u64 <= MAX_BINDING)
}

#[cfg(windows)]
fn load(root: &Path, auth: &Authorization) -> Option<Grant> {
    let mut bytes = Vec::new();
    File::open(binding_path(root, auth.account_id))
        .ok()?
        .take(MAX_BINDING + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BINDING || bytes.is_empty() {
        return None;
    }
    agentmochi_core::credentials::open_runtime(&serde_json::to_vec(auth).ok()?, &bytes, |plain| {
        serde_json::from_slice(plain).ok()
    })
    .ok()?
}

#[cfg(not(windows))]
fn seal(_: &Authorization, _: &Grant) -> Option<Vec<u8>> {
    None
}
#[cfg(not(windows))]
fn load(_: &Path, _: &Authorization) -> Option<Grant> {
    None
}

/// Use one schedule snapshot for both the displayed source and its authorization state.
pub(crate) fn inspect_grant(root: &Path, auth: &Authorization) -> (Option<ApprovedRuntime>, bool) {
    let Some(schedule) = coordination::load_schedule(root, auth.provider, auth.account_id)
        .filter(|s| s.generation == auth.generation)
    else {
        return (None, false);
    };
    let paused = schedule.paused_until_reauth;
    let codex = auth.provider == Provider::Codex;
    if !codex && paused {
        return (None, false);
    }
    let source = match load(root, auth) {
        Some(Grant::Program(b)) if !paused => RuntimeSource::Program(b.path),
        Some(Grant::CodexOAuth(_)) if codex => RuntimeSource::CodexOAuth,
        _ => return (None, paused),
    };
    (
        Some(ApprovedRuntime {
            source,
            generation: auth.generation,
            retrying: schedule.last_outcome == Some(AttemptOutcome::OtherFailure),
        }),
        paused,
    )
}

pub(super) fn forget(root: &Path, id: u64) -> io::Result<()> {
    match fs::remove_file(binding_path(root, id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    coordination::remove_marker(root, Provider::Codex, id);
    cache::clear_codex_snapshot(root, id)
}

// Expand just the short prefix, as the previous version directory may be gone.
// GetLongPathNameW doesn't follow a junction like canonicalize does.
#[cfg(windows)]
fn expand_short_path(path: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    if !path.contains('~') {
        return None;
    }
    let path = Path::new(path);
    let prefix = path.ancestors().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains('~'))
    })?;
    let source: Vec<_> = prefix.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: source is NUL-terminated, the first call queries the buffer
    // length in UTF-16 units, and the second call receives that capacity.
    let size = unsafe { GetLongPathNameW(source.as_ptr(), std::ptr::null_mut(), 0) };
    if !(1..=32768).contains(&size) {
        return None;
    }
    let mut long = vec![0u16; size as usize];
    let count = unsafe { GetLongPathNameW(source.as_ptr(), long.as_mut_ptr(), size) };
    if !(1..size).contains(&count) {
        return None;
    }
    let mut expanded = PathBuf::from(String::from_utf16(&long[..count as usize]).ok()?);
    let suffix = path.strip_prefix(prefix).ok()?;
    if !suffix.as_os_str().is_empty() {
        expanded.push(suffix);
    }
    Some(expanded)
}

#[cfg(not(windows))]
fn expand_short_path(_: &str) -> Option<PathBuf> {
    None
}

fn same_local_path(raw: &str, resolved: &str) -> bool {
    let native = raw.replace('/', "\\");
    native.eq_ignore_ascii_case(resolved)
        || expand_short_path(&native).is_some_and(|p| {
            p.as_os_str()
                .eq_ignore_ascii_case(std::ffi::OsStr::new(resolved))
        })
}

struct PinnedExecutable {
    handle: File,
    resolved: String,
    digest: [u8; 32],
    size: u64,
}

// Pin the bytes the user approved, not a command name or a search path.
// Hold a read-only sharing handle through the process launch and query.
fn inspect_executable(provider: Provider, raw: &str) -> io::Result<PinnedExecutable> {
    let invalid = io::ErrorKind::InvalidInput;
    if !local_path(Path::new(raw)) || raw.trim() != raw {
        return Err(invalid.into());
    }
    let path = match provider {
        Provider::Codex => crate::codex::validate_codex_exe(raw).map_err(|_| invalid)?,
        Provider::GithubCopilot => {
            crate::copilot::validate_runtime_path(raw).map_err(|_| invalid)?
        }
        _ => return Err(invalid.into()),
    };
    pin_executable(&path)
}

// Store candidates already went through registered package and regular-file
// checks. Open directly so a deployment race preserves the original I/O error.
fn pin_executable(path: &Path) -> io::Result<PinnedExecutable> {
    let invalid = io::ErrorKind::InvalidInput;
    let raw = path.to_str().ok_or(invalid)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
    }
    let mut file = options.open(path)?;
    let mut local = path
        .canonicalize()?
        .into_os_string()
        .into_string()
        .map_err(|_| invalid)?;
    const VERBATIM: &str = r"\\?\";
    if local.starts_with(VERBATIM) {
        local.replace_range(..VERBATIM.len(), "");
    }
    let metadata = file.metadata()?;
    if !local_path(Path::new(&local)) || !same_local_path(raw, &local) || !metadata.is_file() {
        return Err(invalid.into());
    }
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut block = vec![0u8; 128 * 1024];
    loop {
        let count = file.read(&mut block)?;
        if count == 0 {
            break;
        }
        hash.update(&block[..count]);
    }
    Ok(PinnedExecutable {
        handle: file,
        resolved: local,
        digest: hash.finish().as_ref().try_into().map_err(|_| invalid)?,
        size: metadata.len(),
    })
}

struct VerifiedProgram {
    // Deny writes and deletion while the runtime is in use.
    _handle: File,
    binding: Binding,
    renew_binding: bool,
}

enum PendingRead {
    Waiting,
    Complete(QueryResult),
    Rebind {
        result: QueryResult,
        sealed: Vec<u8>,
    },
}

struct RuntimeRead {
    result: QueryResult,
    grant: Option<Grant>,
    limit: Option<AttemptOutcome>,
}

fn program_limit(result: &QueryResult) -> Option<AttemptOutcome> {
    (result.status == "rate_limited").then_some(AttemptOutcome::RateLimited {
        retry_after_seconds: None,
    })
}

fn oauth_failure(error: codex_oauth::Error) -> (&'static str, Option<AttemptOutcome>) {
    use agentmochi_adapters::{BalanceError as B, TransportError as T};
    use codex_oauth::Error::*;
    let status = match error {
        Unavailable | Expired => "waiting",
        Changed | Service(B::IdentityMismatch) => "identity_changed",
        ChangedWhileLimited(retry_after_seconds) => {
            return (
                "identity_changed",
                Some(AttemptOutcome::RateLimited {
                    retry_after_seconds,
                }),
            );
        }
        InvalidLogin | Service(B::Unauthorized | B::Forbidden) => "needs_auth",
        NoReading | Service(B::NoUsableData) => "no_reading",
        Service(B::RateLimited {
            retry_after_seconds,
        }) => {
            return (
                "rate_limited",
                Some(AttemptOutcome::RateLimited {
                    retry_after_seconds,
                }),
            );
        }
        Service(B::Transport(T::Timeout)) => "timeout",
        Service(B::Transport(T::Network)) => "network_error",
        Service(_) => "error",
    };
    (status, None)
}

impl Binding {
    fn new(provider: Provider, path: &str, pinned: PinnedExecutable, identity: Identity) -> Self {
        // A short alias can disappear with its versioned package directory.
        let store_alias = provider == Provider::Codex
            && path.contains('~')
            && codex_package::is_store_layout(&pinned.resolved);
        Self {
            path: if store_alias {
                pinned.resolved
            } else {
                path.into()
            },
            executable: pinned.digest,
            identity,
        }
    }

    fn verify(
        mut self,
        provider: Provider,
        registered: impl FnOnce() -> Result<PathBuf, VerificationError>,
    ) -> Result<VerifiedProgram, VerificationError> {
        let expanded = expand_short_path(&self.path);
        let approved = expanded
            .as_deref()
            .and_then(Path::to_str)
            .unwrap_or(&self.path);
        let package = match provider {
            Provider::Codex => codex_package::resolve(Path::new(approved), registered)?,
            _ => None,
        };
        let store_alias = package.is_some() && expanded.is_some();
        let (pinned, upgraded) = match package {
            Some(program) => (pin_executable(&program.path)?, program.upgraded),
            None => (inspect_executable(provider, approved)?, false),
        };
        if upgraded {
            if pinned.size == 0 {
                return Err(VerificationError::Unavailable);
            }
            self.executable = pinned.digest;
        } else if pinned.digest != self.executable {
            return Err(VerificationError::Untrusted);
        }
        // Preserve the verified long name before an upgrade removes a legacy
        // 8.3 alias. Same-version refreshes still require the original digest.
        let renew_binding = upgraded || (store_alias && self.path != pinned.resolved);
        // Launch the exact file we pinned.
        self.path = pinned.resolved;
        Ok(VerifiedProgram {
            _handle: pinned.handle,
            binding: self,
            renew_binding,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent {
    CheckOnce,
    EnableMonitoring,
}

struct Request<'a> {
    root: &'a Path,
    store: &'a ConfigStore,
    config: &'a Config,
    account: &'a Account,
    now: &'a dyn Fn() -> i64,
    oauth: codex_oauth::Reader<'a>,
}

fn query(exe: &Path, request: &Request<'_>, expected: Option<Identity>) -> Reading {
    let read = match request.account.provider {
        Provider::Codex => crate::codex::monitor_query,
        Provider::GithubCopilot => crate::copilot::monitor_query,
        _ => return crate::runtime_reading::failed("unsupported"),
    };
    read(
        exe,
        request.account,
        request.config.refresh_seconds,
        request.now,
        expected,
    )
}

pub(crate) fn enable(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    source: &RuntimeSource,
    now: &dyn Fn() -> i64,
) -> Result<(), State> {
    let http = LazyHttp::default();
    let request = Request::new(root, store, config, account, now, &http);
    match source {
        RuntimeSource::Program(path) => request.enroll(path.trim(), query)?,
        RuntimeSource::CodexOAuth => {
            request.connect_oauth(Intent::EnableMonitoring)?;
        }
    }
    // Set the initial alert baseline without popping a notification on setup.
    let _ = crate::risk::process_account_alert_at(root, account, now(), false, false, false);
    Ok(())
}

pub(crate) fn test_oauth(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    now: &dyn Fn() -> i64,
) -> Result<QueryResult, State> {
    Request::new(root, store, config, account, now, &LazyHttp::default())
        .connect_oauth(Intent::CheckOnce)
}

pub(crate) fn refresh_now(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    generation: u64,
    now: &dyn Fn() -> i64,
) -> Result<QueryResult, State> {
    if generation == 0 || !supports(account.provider) {
        return Err(State::Changed);
    }
    // The path may have advanced while Settings was open. Re-read the protected
    // binding under the account lock, never follow a new grant for the same id.
    Request::new(root, store, config, account, now, &LazyHttp::default())
        .refresh(generation, true, query)
}

pub(super) fn poll(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    generation: u64,
    now: &dyn Fn() -> i64,
    transport: &dyn Transport,
) -> QueryResult {
    Request::new(root, store, config, account, now, transport)
        .refresh(generation, false, query)
        .unwrap_or_else(|state| {
            failure_result(
                root,
                account,
                if state == State::Failed {
                    "error"
                } else {
                    "skipped"
                },
            )
        })
}

impl<'a> Request<'a> {
    fn new(
        root: &'a Path,
        store: &'a ConfigStore,
        config: &'a Config,
        account: &'a Account,
        now: &'a dyn Fn() -> i64,
        transport: &'a dyn Transport,
    ) -> Self {
        Self {
            root,
            store,
            config,
            account,
            now,
            oauth: codex_oauth::Reader::new(transport),
        }
    }

    fn lock_service(&self) -> Result<Option<File>, State> {
        (self.account.provider == Provider::Codex)
            .then(|| coordination::lock_codex(self.root))
            .transpose()
            .map_err(|_| State::Failed)
    }

    fn service_limited(&self, now: i64) -> bool {
        self.account.provider == Provider::Codex
            && coordination::codex_deadlines_excluding_account(
                self.root,
                self.config,
                self.account.id,
                || now,
            )
            .next()
            .is_some()
    }

    // Settings can expose a temporary config.json before the last write commits.
    // Wait for the writer before choosing a program, not while holding it open.
    fn preflight(&self, generation: u64) -> Result<(), State> {
        let _config = self.store.writer().map_err(|_| State::Failed)?;
        self.active(generation).then_some(()).ok_or(State::Changed)
    }

    // Acquire after the external read, in the same order as account removal.
    // The monitor lock alone does not serialize a rename or preference import.
    fn commit_locks(&self) -> Result<(File, ConfigWriter<'_>), State> {
        let monitor = coordination::lock_monitor(self.root).map_err(|_| State::Failed)?;
        let config = self.store.writer().map_err(|_| State::Failed)?;
        Ok((monitor, config))
    }

    fn active(&self, generation: u64) -> bool {
        config_matches(self.store, self.config)
            && coordination::generation_for(self.root, self.account.provider, self.account.id)
                == Some(generation)
    }

    fn available(&self, intent: Intent) -> Result<Vec<Authorization>, State> {
        if !self.account.enabled
            || !self.config.accounts.contains(self.account)
            || !config_matches(self.store, self.config)
        {
            return Err(State::Changed);
        }
        let entries = coordination::load_authorizations_strict(self.root).ok_or(State::Failed)?;
        if entries.iter().any(|a| {
            a.account_id == self.account.id
                || (intent == Intent::EnableMonitoring && a.provider == self.account.provider)
        }) {
            return Err(State::RuntimeConflict);
        }
        Ok(entries)
    }

    fn enroll(
        &self,
        path: &str,
        read: impl FnOnce(&Path, &Self, Option<Identity>) -> Reading,
    ) -> Result<(), State> {
        self.connect(Intent::EnableMonitoring, || {
            let provider = self.account.provider;
            let pinned = inspect_executable(provider, path).map_err(|_| State::InvalidPath)?;
            if pinned.size == 0 {
                return Err(State::InvalidPath);
            }
            let (result, identity) = read(Path::new(path), self, None);
            let grant = identity.map(|id| Grant::Program(Binding::new(provider, path, pinned, id)));
            Ok(RuntimeRead {
                limit: program_limit(&result),
                result,
                grant,
            })
        })
        .map(|_| ())
    }

    fn connect_oauth(&self, intent: Intent) -> Result<QueryResult, State> {
        if self.account.provider != Provider::Codex {
            return Err(State::Unsupported);
        }
        self.connect(intent, || Ok(self.read_oauth(None)))
    }

    fn read_oauth(&self, expected: Option<codex_oauth::Binding>) -> RuntimeRead {
        match self.oauth.read(expected, self.now) {
            Ok((result, binding)) => RuntimeRead {
                result,
                grant: Some(Grant::CodexOAuth(binding)),
                limit: None,
            },
            Err(error) => {
                let (status, limit) = oauth_failure(error);
                RuntimeRead {
                    result: failed(status).0,
                    grant: None,
                    limit,
                }
            }
        }
    }

    // The service wait survives revocation and identity changes. Only commit
    // the account's copy if its grant and configuration still match.
    fn limited_schedule(
        &self,
        schedule: &AccountSchedule,
        limit: Option<AttemptOutcome>,
        time: i64,
        jitter: u64,
    ) -> Result<Option<AccountSchedule>, State> {
        let Some(outcome) = limit else {
            return Ok(None);
        };
        let mut limited = schedule.clone();
        limited.record(time, outcome, jitter);
        if self.account.provider == Provider::Codex {
            coordination::save_codex_limit(self.root, &limited).map_err(|_| State::Failed)?;
        }
        Ok(Some(limited))
    }

    fn connect(
        &self,
        intent: Intent,
        read: impl FnOnce() -> Result<RuntimeRead, State>,
    ) -> Result<QueryResult, State> {
        let (root, provider, id) = (self.root, self.account.provider, self.account.id);
        if !supports(provider) {
            return Err(State::Unsupported);
        }
        let _service = self.lock_service()?;
        let _account_lock = cache::lock_account(root, provider, id).map_err(|_| State::Failed)?;
        {
            let _config = self.store.writer().map_err(|_| State::Failed)?;
            self.available(intent)?;
        }
        let start = (self.now)();
        let mut schedule = coordination::load_schedule(root, provider, id)
            .unwrap_or_else(|| AccountSchedule::new(0, self.config.refresh_seconds, start));
        if schedule.manual_rate_limit_wait(start).is_some() || self.service_limited(start) {
            return Err(State::Limited);
        }
        let RuntimeRead {
            result,
            grant,
            limit,
        } = read()?;
        let time = (self.now)();
        let limited = self.limited_schedule(&schedule, limit, time, 0)?;
        let (_monitor, config_guard) = self.commit_locks()?;
        let mut entries = self.available(intent)?;
        if result.status != "ok" {
            return Err(match result.status.as_str() {
                "identity_changed" | "waiting" => State::Auth,
                "rate_limited" => {
                    coordination::save_schedule(root, provider, id, &limited.ok_or(State::Failed)?)
                        .map_err(|_| State::Failed)?;
                    State::Limited
                }
                status => crate::connections::classify(status),
            });
        }
        let binding = grant.ok_or(State::Auth)?;
        if intent == Intent::CheckOnce {
            return Ok(result);
        }
        let generation = coordination::now_ns().max(schedule.generation.saturating_add(1));
        let auth = Authorization {
            provider,
            account_id: id,
            generation,
        };
        let sealed = seal(&auth, &binding).ok_or(State::Failed)?;
        entries.push(auth);
        entries.sort_by_key(|a| (provider_segment(a.provider), a.account_id));
        schedule.set_refresh_seconds(self.config.refresh_seconds);
        schedule.authorize(generation, time);
        schedule.record(time, AttemptOutcome::Success, 0);
        let file = binding_path(root, id);
        let rollback = (provider == Provider::GithubCopilot)
            .then(|| cache::backup_copilot_snapshot(root, id))
            .transpose()
            .map_err(|_| State::Failed)?;
        coordination::atomic_write(&file, &sealed).map_err(|_| State::Failed)?;
        // Publish the grant last. A partially written binding cannot start a process.
        let commit = (|| {
            self.save(&schedule, &result, time)?;
            if !config_matches(self.store, self.config) {
                return Err(State::Changed);
            }
            coordination::save_authorizations(root, &entries).map_err(|_| State::Failed)
        })();
        if let Err(error) = commit {
            let _ = forget(root, id);
            if let Some(restore) = rollback {
                restore().map_err(|_| State::Failed)?;
            }
            return Err(error);
        }
        drop(config_guard);
        drop(_service);
        coordination::remove_marker(root, provider, id);
        records::record_success(
            root,
            provider,
            id,
            result.last_success_unix.unwrap_or(time),
            time,
            &result.metrics,
        );
        Ok(result)
    }

    fn refresh(
        &self,
        generation: u64,
        manual: bool,
        read: impl FnOnce(&Path, &Self, Option<Identity>) -> Reading,
    ) -> Result<QueryResult, State> {
        self.refresh_with_registry(generation, manual, codex_package::registered, read)
    }

    fn refresh_with_registry(
        &self,
        generation: u64,
        manual: bool,
        registered: impl FnOnce() -> Result<PathBuf, VerificationError>,
        read: impl FnOnce(&Path, &Self, Option<Identity>) -> Reading,
    ) -> Result<QueryResult, State> {
        let (root, provider, id) = (self.root, self.account.provider, self.account.id);
        let _service = self.lock_service()?;
        let _account_lock = cache::lock_account(root, provider, id).map_err(|_| State::Failed)?;
        let mut schedule = coordination::load_schedule(root, provider, id).ok_or(State::Changed)?;
        schedule.set_refresh_seconds(self.config.refresh_seconds);
        let start = (self.now)();
        if schedule.paused_until_reauth {
            return Err(State::RuntimeChanged);
        }
        if manual && schedule.manual_rate_limit_wait(start).is_some() {
            return Err(State::Limited);
        }
        if schedule.generation != generation || (!manual && !schedule.is_due(start)) {
            return Err(State::Changed);
        }
        if self.service_limited(start) {
            return Err(State::Limited);
        }
        self.preflight(generation)?;
        let auth = Authorization {
            provider,
            account_id: id,
            generation,
        };
        let mut limit = None;
        let attempt = match load(root, &auth) {
            Some(Grant::CodexOAuth(binding)) if provider == Provider::Codex => {
                if !self.active(generation) {
                    return Err(State::Changed);
                }
                let read = self.read_oauth(Some(binding));
                limit = read.limit;
                if read.result.status == "waiting" {
                    PendingRead::Waiting
                } else {
                    PendingRead::Complete(read.result)
                }
            }
            Some(Grant::Program(binding)) => match binding.verify(provider, registered) {
                Ok(program) => {
                    if !self.active(generation) {
                        return Err(State::Changed);
                    }
                    let binding = program.binding;
                    let (result, identity) =
                        read(Path::new(&binding.path), self, Some(binding.identity));
                    limit = program_limit(&result);
                    match result.status.as_str() {
                        "ok" if identity != Some(binding.identity) => {
                            PendingRead::Complete(failed("identity_changed").0)
                        }
                        "ok" if program.renew_binding => {
                            let sealed =
                                seal(&auth, &Grant::Program(binding)).ok_or(State::Failed)?;
                            PendingRead::Rebind { result, sealed }
                        }
                        _ => PendingRead::Complete(result),
                    }
                }
                Err(VerificationError::Unavailable) => PendingRead::Waiting,
                Err(VerificationError::Untrusted) => PendingRead::Complete(failed("needs_auth").0),
            },
            _ => PendingRead::Complete(failed("needs_auth").0),
        };
        let time = (self.now)();
        let jitter = jitter_for(id, time);
        let limited = self.limited_schedule(&schedule, limit, time, jitter)?;
        let (_monitor, config_guard) = self.commit_locks()?;
        if !self.active(generation) {
            return Err(State::Changed);
        }
        let retry_later = |mut schedule: AccountSchedule| {
            schedule.record_retry_later(time);
            coordination::save_schedule(root, provider, id, &schedule)
                .map_err(|_| State::Failed)?;
            Ok(failure_result(root, self.account, "waiting"))
        };
        let mut result = match attempt {
            PendingRead::Waiting => return retry_later(schedule),
            PendingRead::Complete(result) => result,
            PendingRead::Rebind { result, sealed } => {
                // Persist the trusted version floor before publishing a successful
                // refresh. If the binding is locked, keep the last known reading.
                if coordination::atomic_write(&binding_path(root, id), &sealed).is_err() {
                    return retry_later(schedule);
                }
                result
            }
        };
        let outcome = match result.status.as_str() {
            "ok" => AttemptOutcome::Success,
            "identity_changed" | "needs_auth" | "unsupported" => AttemptOutcome::AuthFailure,
            "rate_limited" => limit.ok_or(State::Failed)?,
            "timeout" | "network_error" => AttemptOutcome::NetworkFailure,
            _ => AttemptOutcome::OtherFailure,
        };
        if outcome != AttemptOutcome::Success {
            result = failure_result(
                root,
                self.account,
                if outcome == AttemptOutcome::AuthFailure {
                    "needs_auth"
                } else {
                    &result.status
                },
            );
        }
        if matches!(outcome, AttemptOutcome::RateLimited { .. }) {
            schedule = limited.ok_or(State::Failed)?;
        } else {
            schedule.record(time, outcome, jitter);
        }
        self.save(&schedule, &result, time)?;
        drop(config_guard);
        drop(_service);
        if outcome == AttemptOutcome::Success {
            records::record_success(
                root,
                provider,
                id,
                result.last_success_unix.unwrap_or(time),
                time,
                &result.metrics,
            );
        } else {
            records::record_diagnostic(
                root,
                provider,
                id,
                time,
                records::diagnostic_outcome(outcome),
            );
        }
        Ok(result)
    }

    fn save(
        &self,
        schedule: &AccountSchedule,
        result: &QueryResult,
        time: i64,
    ) -> Result<(), State> {
        let (root, p, id) = (self.root, self.account.provider, self.account.id);
        let status = match result.status.as_str() {
            "ok" => SnapshotStatus::Ok,
            "needs_auth" => SnapshotStatus::NeedsAuth,
            _ => SnapshotStatus::Error,
        };
        let snapshot = Snapshot {
            status,
            last_success_unix: result.last_success_unix,
            last_attempt_unix: time,
            metrics: result.metrics.clone(),
        };
        coordination::save_schedule(root, p, id, schedule).map_err(|_| State::Failed)?;
        match cache::write_snapshot_locked(self.store, root, self.config, p, id, snapshot) {
            Ok(WriteOutcome::Written) => Ok(()),
            Ok(WriteOutcome::ConfigChanged) => Err(State::Changed),
            Err(_) => Err(State::Failed),
        }
    }
}

#[cfg(all(test, windows))]
mod tests;
