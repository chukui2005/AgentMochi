//! Codex 本地 app-server 额度读取。
//!
//! 手动查询由用户逐次确认，自动监控由调度器核对授权和路径。
//! 每次查询使用独立的 stdio 会话。不读取凭据或日志，不保存原始响应。

use agentmochi_adapters::{CodexQuotaReport, parse_codex_rate_limits};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
    scheduler::{AccountSchedule, AttemptOutcome},
};
use serde_json::{Value, json};
use std::{
    error::Error,
    fmt, fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use crate::{
    cache, coordination,
    quota::{CODEX_SOURCE, QuotaDetail, QuotaError, QuotaOutput},
    refresh::{BOUND_RUNTIME_HINT, runtime_bound},
    report::{codex_credits_metrics, quota_metrics},
    runtime_reading::{Identity, LoginCheck, Reading, failed},
};

pub const CODEX_TOTAL_TIMEOUT_SECONDS: u64 = 15;
pub const CODEX_MAX_LINE_BYTES: usize = 64 * 1024;
pub const CODEX_MAX_TOTAL_BYTES: usize = 256 * 1024;
const MAX_IGNORED_LINES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodexError {
    InvalidExePath,
    RelativeExePath,
    ExeNotFile,
    NotCodexExe,
    SpawnFailed,
    SendFailed,
    Closed,
    Timeout,
    Protocol,
    ResponseTooLarge,
    NoUsableData,
    IdentityChanged,
    RateLimited,
    AuthRequired,
    MonitoringActive,
    ContextChanged,
    ScheduleUnavailable,
}

impl fmt::Display for CodexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExePath => write!(f, "Codex 可执行文件路径无效"),
            Self::RelativeExePath => {
                write!(f, "Codex 可执行文件必须是绝对路径，禁止相对路径")
            }
            Self::ExeNotFile => write!(f, "Codex 可执行文件不存在或不是文件"),
            Self::NotCodexExe => write!(f, "Codex 可执行文件名必须是 codex.exe"),
            Self::SpawnFailed => write!(f, "无法启动 Codex app-server"),
            Self::SendFailed => write!(f, "无法向 Codex app-server 发送请求"),
            Self::Closed => write!(f, "Codex app-server 提前关闭"),
            Self::Timeout => write!(f, "Codex app-server 请求超时"),
            Self::Protocol => write!(f, "Codex app-server 协议响应无效"),
            Self::ResponseTooLarge => write!(f, "Codex app-server 响应超出长度上限"),
            Self::NoUsableData => write!(f, "Codex app-server 没有返回可用的额度数据"),
            Self::IdentityChanged => write!(f, "无法确认原 Codex 登录，请重新授权"),
            Self::RateLimited => write!(f, "Codex 请求被限流，请稍后重试"),
            Self::AuthRequired => write!(f, "请先在 Codex 中登录"),
            Self::MonitoringActive => f.write_str(BOUND_RUNTIME_HINT),
            Self::ContextChanged => write!(f, "账号配置已变化，请重新查询"),
            Self::ScheduleUnavailable => write!(f, "无法访问 Codex 的本地限流记录"),
        }
    }
}

impl Error for CodexError {}

/// 仅接受绝对路径、文件名为 codex.exe 且真实存在的文件。
pub fn validate_codex_exe(raw: &str) -> Result<PathBuf, CodexError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CodexError::InvalidExePath);
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(CodexError::RelativeExePath);
    }
    let has_drive = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    if !has_drive {
        return Err(CodexError::InvalidExePath);
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(CodexError::InvalidExePath);
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(CodexError::InvalidExePath);
    };
    if !name.eq_ignore_ascii_case("codex.exe") {
        return Err(CodexError::NotCodexExe);
    }
    let metadata = fs::metadata(&path).map_err(|_| CodexError::ExeNotFile)?;
    if !metadata.is_file() {
        return Err(CodexError::ExeNotFile);
    }
    Ok(path)
}

/// 确认提示。明确说明仅本次、仅当前登录由用户确认、不读取凭据或日志、不猜测身份。
pub fn codex_notice(account: &Account, exe: &Path) -> String {
    format!(
        "将启动 Codex 本地 app-server 读取额度（仅本次，不保存路径）：\n  账号 #{} ({})\n  可执行文件 {}\n仅读取当前本机 Codex 登录的额度；本工具不读取凭据或日志，也不猜测账号身份。\n请确认本次当前登录对应上述别名和路径。",
        account.id,
        account.alias,
        exe.display()
    )
}

pub trait CodexConnection {
    fn send(&mut self, line: &str) -> Result<(), CodexError>;
    fn recv(&mut self, timeout: Duration) -> Result<String, CodexError>;
    fn shutdown(&mut self);
}

pub trait CodexConnectionFactory {
    fn connect(&self, exe: &Path) -> Result<Box<dyn CodexConnection>, CodexError>;
}

pub struct StdCodexFactory;

impl CodexConnectionFactory for StdCodexFactory {
    fn connect(&self, exe: &Path) -> Result<Box<dyn CodexConnection>, CodexError> {
        Ok(Box::new(StdCodexConnection::spawn(exe)?))
    }
}

#[derive(Debug)]
enum CodexIoError {
    TooLarge,
    InvalidUtf8,
    Io,
}

pub struct StdCodexConnection {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Result<String, CodexIoError>>,
}

impl StdCodexConnection {
    pub fn spawn(exe: &Path) -> Result<Self, CodexError> {
        let mut command = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| CodexError::SpawnFailed)?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CodexError::SpawnFailed);
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CodexError::SpawnFailed);
        };
        let (sender, receiver) = mpsc::channel();
        let _ = std::thread::spawn(move || {
            let mut reader = LineReader::new(stdout);
            let mut total = 0usize;
            loop {
                match reader.next_line(CODEX_MAX_LINE_BYTES, CODEX_MAX_TOTAL_BYTES, &mut total) {
                    Ok(Some(bytes)) => match String::from_utf8(bytes) {
                        Ok(line) => {
                            if sender.send(Ok(line)).is_err() {
                                break;
                            }
                        }
                        Err(_) => {
                            let _ = sender.send(Err(CodexIoError::InvalidUtf8));
                            break;
                        }
                    },
                    Ok(None) => break,
                    Err(error) => {
                        let _ = sender.send(Err(error));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            stdin: Some(stdin),
            lines: receiver,
        })
    }

    fn shutdown_child(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl CodexConnection for StdCodexConnection {
    fn send(&mut self, line: &str) -> Result<(), CodexError> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(CodexError::Closed);
        };
        stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .map_err(|_| CodexError::SendFailed)
    }

    fn recv(&mut self, timeout: Duration) -> Result<String, CodexError> {
        match self.lines.recv_timeout(timeout) {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(CodexIoError::TooLarge)) => Err(CodexError::ResponseTooLarge),
            Ok(Err(CodexIoError::InvalidUtf8)) => Err(CodexError::Protocol),
            Ok(Err(CodexIoError::Io)) => Err(CodexError::Closed),
            Err(RecvTimeoutError::Timeout) => Err(CodexError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(CodexError::Closed),
        }
    }

    fn shutdown(&mut self) {
        self.shutdown_child();
    }
}

impl Drop for StdCodexConnection {
    fn drop(&mut self) {
        self.shutdown_child();
    }
}

struct LineReader<R> {
    inner: R,
    buffer: [u8; 8192],
    position: usize,
    filled: usize,
}

impl<R: Read> LineReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            buffer: [0; 8192],
            position: 0,
            filled: 0,
        }
    }

    fn next_line(
        &mut self,
        max_line: usize,
        max_total: usize,
        total: &mut usize,
    ) -> Result<Option<Vec<u8>>, CodexIoError> {
        let mut line = Vec::new();
        loop {
            if self.position == self.filled {
                match self.inner.read(&mut self.buffer) {
                    Ok(0) => {
                        if line.is_empty() {
                            return Ok(None);
                        }
                        if line.last() == Some(&b'\r') {
                            line.pop();
                        }
                        if line.len() > max_line {
                            return Err(CodexIoError::TooLarge);
                        }
                        *total = total.saturating_add(line.len());
                        if *total > max_total {
                            return Err(CodexIoError::TooLarge);
                        }
                        return Ok(Some(line));
                    }
                    Ok(read) => {
                        self.position = 0;
                        self.filled = read;
                    }
                    Err(_) => return Err(CodexIoError::Io),
                }
            }
            let slice = &self.buffer[self.position..self.filled];
            if let Some(index) = slice.iter().position(|byte| *byte == b'\n') {
                let chunk = &slice[..index];
                if line.len().saturating_add(chunk.len()) > max_line {
                    return Err(CodexIoError::TooLarge);
                }
                line.extend_from_slice(chunk);
                self.position += index + 1;
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                *total = total.saturating_add(line.len()).saturating_add(1);
                if *total > max_total {
                    return Err(CodexIoError::TooLarge);
                }
                return Ok(Some(line));
            }
            if line.len().saturating_add(slice.len()) > max_line {
                return Err(CodexIoError::TooLarge);
            }
            line.extend_from_slice(slice);
            self.position = self.filled;
        }
    }
}

pub enum CodexQuotaOutcome {
    Limits(CodexQuotaReport),
    NeedsAuth,
    Unsupported,
}

/// 执行一次完整协议会话；无论成功、失败或超时都会关闭并等待子进程。
pub fn query_codex(
    connection: &mut dyn CodexConnection,
    timeout: Duration,
) -> Result<CodexQuotaOutcome, CodexError> {
    let result = run_session(connection, timeout, None);
    connection.shutdown();
    result
}

fn run_session(
    connection: &mut dyn CodexConnection,
    timeout: Duration,
    mut login: Option<&mut LoginCheck>,
) -> Result<CodexQuotaOutcome, CodexError> {
    let deadline = Instant::now() + timeout;
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "clientInfo": {
                "name": "agentmochi",
                "title": "AgentMochi",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    });
    send_json(connection, &initialize, deadline)?;
    let _ = wait_response(connection, 1, deadline)?;
    send_line(
        connection,
        r#"{"jsonrpc":"2.0","method":"initialized"}"#,
        deadline,
    )?;
    match read_account(connection, 2, deadline, login.as_deref_mut())? {
        AccountState::NeedsAuth => return Ok(CodexQuotaOutcome::NeedsAuth),
        AccountState::Unsupported => return Ok(CodexQuotaOutcome::Unsupported),
        AccountState::Ready => {}
    }
    let limits_request = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "account/rateLimits/read"
    });
    send_json(connection, &limits_request, deadline)?;
    let result = wait_response(connection, 3, deadline)?;
    if let Some(login) = login
        && !matches!(
            read_account(connection, 4, deadline, Some(login))?,
            AccountState::Ready
        )
    {
        return Err(CodexError::IdentityChanged);
    }
    let report = parse_codex_rate_limits(&result).map_err(|_| CodexError::NoUsableData)?;
    Ok(CodexQuotaOutcome::Limits(report))
}

fn read_account(
    connection: &mut dyn CodexConnection,
    id: u64,
    deadline: Instant,
    login: Option<&mut LoginCheck>,
) -> Result<AccountState, CodexError> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "account/read",
        "params": {"refreshToken": false}
    });
    send_json(connection, &request, deadline)?;
    let result = wait_response(connection, id, deadline)?;
    let state = account_state(&result)?;
    if let Some(login) = login
        && matches!(state, AccountState::Ready)
        && !login.matches(
            result.pointer("/account/email").and_then(Value::as_str),
            result
                .pointer("/account/workspaceName")
                .and_then(Value::as_str),
        )
    {
        return Err(CodexError::IdentityChanged);
    }
    Ok(state)
}

fn remaining(deadline: Instant) -> Result<Duration, CodexError> {
    let now = Instant::now();
    if now >= deadline {
        Err(CodexError::Timeout)
    } else {
        Ok(deadline - now)
    }
}

fn send_json(
    connection: &mut dyn CodexConnection,
    value: &Value,
    deadline: Instant,
) -> Result<(), CodexError> {
    let line = serde_json::to_string(value).map_err(|_| CodexError::Protocol)?;
    send_line(connection, &line, deadline)
}

fn send_line(
    connection: &mut dyn CodexConnection,
    line: &str,
    deadline: Instant,
) -> Result<(), CodexError> {
    let _ = remaining(deadline)?;
    connection.send(line)
}

fn wait_response(
    connection: &mut dyn CodexConnection,
    expected_id: u64,
    deadline: Instant,
) -> Result<Value, CodexError> {
    let mut received_bytes = 0usize;
    let mut ignored_lines = 0usize;
    loop {
        let timeout = remaining(deadline)?;
        let line = connection.recv(timeout)?;
        if Instant::now() >= deadline {
            return Err(CodexError::Timeout);
        }
        received_bytes = received_bytes.saturating_add(line.len());
        if line.len() > CODEX_MAX_LINE_BYTES || received_bytes > CODEX_MAX_TOTAL_BYTES {
            return Err(CodexError::ResponseTooLarge);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(trimmed).map_err(|_| CodexError::Protocol)?;
        let object = value.as_object().ok_or(CodexError::Protocol)?;
        if object.contains_key("method") {
            skip_line(&mut ignored_lines)?;
            continue;
        }
        let matches = match object.get("id") {
            Some(Value::Number(number)) => number.as_u64() == Some(expected_id),
            Some(Value::String(text)) => text.parse::<u64>().ok() == Some(expected_id),
            _ => false,
        };
        if !matches {
            skip_line(&mut ignored_lines)?;
            continue;
        }
        if let Some(error) = object.get("error").filter(|error| !error.is_null()) {
            return Err(match error.get("code").and_then(Value::as_i64) {
                Some(429 | -429) => CodexError::RateLimited,
                Some(401 | -401) => CodexError::AuthRequired,
                _ => CodexError::Protocol,
            });
        }
        let result = object.get("result").cloned().ok_or(CodexError::Protocol)?;
        if result.is_null() {
            return Err(CodexError::Protocol);
        }
        return Ok(result);
    }
}

fn skip_line(ignored_lines: &mut usize) -> Result<(), CodexError> {
    *ignored_lines += 1;
    if *ignored_lines > MAX_IGNORED_LINES {
        Err(CodexError::ResponseTooLarge)
    } else {
        Ok(())
    }
}

enum AccountState {
    Ready,
    NeedsAuth,
    Unsupported,
}

fn account_state(result: &Value) -> Result<AccountState, CodexError> {
    let object = result.as_object().ok_or(CodexError::Protocol)?;
    let account = object.get("account").ok_or(CodexError::Protocol)?;
    if account.is_null() {
        return Ok(AccountState::NeedsAuth);
    }
    let account = account.as_object().ok_or(CodexError::Protocol)?;
    match account.get("type").and_then(Value::as_str) {
        Some("chatgpt") => Ok(AccountState::Ready),
        Some("apiKey") => Ok(AccountState::Unsupported),
        _ => Ok(AccountState::Unsupported),
    }
}

/// Called on the scheduler's blocking worker after authorization and path checks.
pub(crate) fn monitor_query(
    exe: &Path,
    account: &Account,
    refresh_seconds: u32,
    now: &dyn Fn() -> i64,
    expected: Option<Identity>,
) -> Reading {
    if !account.enabled || account.provider != Provider::Codex || refresh_seconds == 0 {
        return failed("error");
    }
    let Ok(exe) = validate_codex_exe(exe.to_str().unwrap_or_default()) else {
        return failed("error");
    };
    let Ok(mut connection) = StdCodexFactory.connect(&exe) else {
        return failed("error");
    };
    monitor_session(&mut *connection, now, expected)
}

fn monitor_session(
    connection: &mut dyn CodexConnection,
    now: &dyn Fn() -> i64,
    expected: Option<Identity>,
) -> Reading {
    let mut login = LoginCheck::new(Provider::Codex, expected);
    let result = run_session(
        connection,
        Duration::from_secs(CODEX_TOTAL_TIMEOUT_SECONDS),
        Some(&mut login),
    );
    connection.shutdown();
    match result {
        Ok(CodexQuotaOutcome::Limits(report)) => verified_reading(login, report, now()),
        Err(CodexError::IdentityChanged) => failed("identity_changed"),
        Ok(CodexQuotaOutcome::NeedsAuth) | Err(CodexError::AuthRequired) => failed("needs_auth"),
        Ok(CodexQuotaOutcome::Unsupported) => failed("unsupported"),
        Err(CodexError::Timeout) => failed("timeout"),
        Err(CodexError::NoUsableData) => failed("no_reading"),
        Err(CodexError::RateLimited) => failed("rate_limited"),
        Err(_) => failed("error"),
    }
}

pub(crate) fn verified_reading(
    login: LoginCheck,
    report: CodexQuotaReport,
    observed: i64,
) -> Reading {
    let details: Vec<_> = report.windows.into_iter().map(QuotaDetail::new).collect();
    let mut metrics = quota_metrics(&details);
    metrics.extend(codex_credits_metrics(&report.credits));
    login.finish(metrics, observed)
}

/// 单次 Codex 额度查询。禁用、路径不合法或用户取消时不会启动任何进程。
pub fn run_codex_quota(
    store: &ConfigStore,
    account_id: u64,
    codex_exe: &str,
    factory: &dyn CodexConnectionFactory,
    confirm: &dyn Fn(&Account, &Path) -> bool,
    now: &dyn Fn() -> i64,
) -> Result<QuotaOutput, QuotaError> {
    let config = store.load()?;
    let account = config
        .accounts
        .iter()
        .find(|account| account.id == account_id)
        .ok_or(QuotaError::AccountNotFound)?;
    if !account.enabled {
        return Err(QuotaError::Disabled);
    }
    if account.provider != Provider::Codex {
        return Err(QuotaError::UnsupportedProvider);
    }
    let config_path = store.path();
    let root = config_path.parent().ok_or(CodexError::ContextChanged)?;
    if runtime_bound(root, account) {
        return Err(CodexError::MonitoringActive.into());
    }
    let exe = validate_codex_exe(codex_exe).map_err(QuotaError::Codex)?;
    if !confirm(account, &exe) {
        return Err(QuotaError::Cancelled);
    }
    let check_account = || -> Result<(), QuotaError> {
        if store.load()? != config {
            return Err(CodexError::ContextChanged.into());
        }
        if runtime_bound(root, account) {
            return Err(CodexError::MonitoringActive.into());
        }
        Ok(())
    };
    let load_schedule = || coordination::load_schedule(root, account.provider, account_id);
    let lock = || {
        cache::lock_account(root, account.provider, account_id)
            .map_err(|_| CodexError::ScheduleUnavailable)
    };
    // A standalone read with no prior scheduling state must not create cache
    // directories. Serialize against existing schedules, or acquire the lock
    // before recording the first 429. No quota or executable path is persisted.
    let service =
        coordination::lock_codex_if_exists(root).map_err(|_| CodexError::ScheduleUnavailable)?;
    let guard = if service.is_some() && load_schedule().is_some() {
        Some(lock()?)
    } else {
        None
    };
    check_account()?;
    if coordination::codex_deadlines_excluding_account(root, &config, account_id, now)
        .next()
        .is_some()
        || load_schedule().is_some_and(|s| s.manual_rate_limit_wait(now()).is_some())
    {
        return Err(CodexError::RateLimited.into());
    }
    let mut connection = factory.connect(&exe).map_err(QuotaError::Codex)?;
    let outcome = query_codex(
        &mut *connection,
        Duration::from_secs(CODEX_TOTAL_TIMEOUT_SECONDS),
    );
    if matches!(outcome, Err(CodexError::RateLimited)) {
        let _service = match service {
            Some(guard) => guard,
            None => coordination::lock_codex(root).map_err(|_| CodexError::ScheduleUnavailable)?,
        };
        let _guard = match guard {
            Some(guard) => guard,
            None => lock()?,
        };
        let time = now();
        let mut schedule = load_schedule()
            .unwrap_or_else(|| AccountSchedule::new(0, config.refresh_seconds, time));
        if schedule.manual_rate_limit_wait(time).is_none() {
            schedule.set_refresh_seconds(config.refresh_seconds);
            schedule.record(
                time,
                AttemptOutcome::RateLimited {
                    retry_after_seconds: None,
                },
                0,
            );
            coordination::save_codex_limit(root, &schedule)
                .map_err(|_| CodexError::ScheduleUnavailable)?;
            check_account()?;
            coordination::save_schedule(root, account.provider, account_id, &schedule)
                .map_err(|_| CodexError::ScheduleUnavailable)?;
        }
        return Err(CodexError::RateLimited.into());
    }
    check_account()?;
    let refresh_seconds = config.refresh_seconds;
    match outcome? {
        CodexQuotaOutcome::Limits(report) => {
            let now_unix = now();
            let expires = now_unix.saturating_add(i64::from(refresh_seconds).saturating_mul(2));
            let CodexQuotaReport { windows, credits } = report;
            // The one-shot check must meet the same freshness rule as monitoring.
            // Add-on credits cannot make an expired subscription window current.
            if !windows.is_empty()
                && !windows.iter().any(|w| {
                    w.remaining_percent().is_some()
                        && w.reset_at_unix.is_none_or(|reset| reset > now_unix)
                })
            {
                return Err(CodexError::NoUsableData.into());
            }
            let details = windows.into_iter().map(QuotaDetail::new).collect();
            Ok(QuotaOutput::new(
                Provider::Codex,
                account.id,
                &account.alias,
                "ok",
                CODEX_SOURCE,
                false,
                Some(now_unix),
                refresh_seconds,
                Some(expires),
                details,
                credits,
            ))
        }
        CodexQuotaOutcome::NeedsAuth => Ok(QuotaOutput::new(
            Provider::Codex,
            account.id,
            &account.alias,
            "needs_auth",
            CODEX_SOURCE,
            false,
            None,
            refresh_seconds,
            None,
            Vec::new(),
            Vec::new(),
        )),
        CodexQuotaOutcome::Unsupported => Ok(QuotaOutput::new(
            Provider::Codex,
            account.id,
            &account.alias,
            "unsupported",
            CODEX_SOURCE,
            false,
            None,
            refresh_seconds,
            None,
            Vec::new(),
            Vec::new(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, io::Cursor};

    struct MockRpc {
        replies: VecDeque<Value>,
        requests: Vec<Value>,
        closed: bool,
    }

    impl CodexConnection for MockRpc {
        fn send(&mut self, line: &str) -> Result<(), CodexError> {
            self.requests.push(serde_json::from_str(line).unwrap());
            Ok(())
        }

        fn recv(&mut self, _timeout: Duration) -> Result<String, CodexError> {
            self.replies
                .pop_front()
                .map(|v| v.to_string())
                .ok_or(CodexError::Timeout)
        }

        fn shutdown(&mut self) {
            self.closed = true;
        }
    }

    fn mock(before: Option<&str>, after: Option<&str>) -> MockRpc {
        let login = |id: u64, email: Option<&str>| json!({"id":id,"result":{"account":{"type":"chatgpt","email":email}}});
        MockRpc {
            replies: [
                json!({"id":1,"result":{}}),
                login(2, before),
                json!({"id":3,"result":{"rateLimits":{
                    "limitId":"codex",
                    "primary":{"usedPercent":64,"windowDurationMins":300,"resetsAt":1700003600},
                    "credits":{"hasCredits":true,"unlimited":false,"balance":"12.5"}
                }}}),
                login(4, after),
            ]
            .into(),
            requests: Vec::new(),
            closed: false,
        }
    }

    #[test]
    fn codex_monitor_checks_the_login_before_and_after_limits() {
        let now = || 1_700_000_000;
        let user = Some("work@example.test");
        let mut rpc = mock(user, user);
        let (sample, fingerprint) = monitor_session(&mut rpc, &now, None);
        assert!(rpc.closed && fingerprint.is_some());
        assert_eq!(sample.status, "ok");
        assert_eq!(sample.last_success_unix, Some(now()));
        assert_eq!(sample.metrics.len(), 2);
        assert!(
            !serde_json::to_string(&sample)
                .unwrap()
                .contains("example.test")
        );
        assert_eq!(
            rpc.requests
                .iter()
                .map(|v| v["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "initialize",
                "initialized",
                "account/read",
                "account/rateLimits/read",
                "account/read"
            ]
        );
        for index in [2, 4] {
            assert_eq!(rpc.requests[index]["params"], json!({"refreshToken":false}));
        }
        assert_eq!(
            monitor_session(&mut mock(user, user), &now, fingerprint),
            (sample, fingerprint)
        );
        let other = Some("personal@example.test");
        for (before, after, sent) in [
            (other, user, 3),
            (None, user, 3),
            (user, other, 5),
            (user, None, 5),
        ] {
            let mut rpc = mock(before, after);
            assert_eq!(
                monitor_session(&mut rpc, &now, fingerprint),
                failed("identity_changed")
            );
            assert!(rpc.closed);
            assert_eq!(rpc.requests.len(), sent);
        }
        assert_eq!(
            monitor_session(&mut mock(None, None), &now, None),
            failed("identity_changed")
        );
        let mut manual = mock(None, None);
        assert!(matches!(
            query_codex(&mut manual, Duration::from_secs(1)),
            Ok(CodexQuotaOutcome::Limits(_))
        ));
        assert_eq!(manual.requests.len(), 4);
    }

    #[test]
    fn codex_monitor_includes_workspace_name_if_available() {
        let user = Some("same@example.test");
        let mut rpc = mock(user, user);
        for index in [1, 3] {
            rpc.replies[index]["result"]["account"]["workspaceName"] = json!("Example Team");
        }
        let (sample, fingerprint) = monitor_session(&mut rpc, &|| 0, None);
        assert_eq!(sample.status, "ok");
        assert!(
            !serde_json::to_string(&sample)
                .unwrap()
                .contains("Example Team")
        );
        let mut other = mock(user, user);
        other.replies[1]["result"]["account"]["workspaceName"] = json!("Other Team");
        assert_eq!(
            monitor_session(&mut other, &|| 0, fingerprint),
            failed("identity_changed")
        );
        assert_eq!(other.requests.len(), 3);
    }

    #[test]
    fn standalone_codex_queries_honor_429_and_monitor_binding() {
        struct Limited(std::cell::Cell<u32>);
        impl CodexConnectionFactory for Limited {
            fn connect(&self, _: &Path) -> Result<Box<dyn CodexConnection>, CodexError> {
                self.0.set(self.0.get() + 1);
                let mut rpc = mock(Some("work@example.test"), None);
                rpc.replies[2] = json!({"id":3,"error":{"code":429,"message":"private"}});
                Ok(Box::new(rpc))
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let exe = root.join("codex.exe");
        std::fs::write(&exe, b"fictional").unwrap();
        let account = Account {
            id: 4,
            provider: Provider::Codex,
            alias: "work".into(),
            enabled: true,
        };
        let store = ConfigStore::new(root);
        store.init().unwrap();
        store
            .update(|cfg| {
                cfg.accounts.push(account.clone());
                cfg.accounts.push(Account {
                    id: 5,
                    alias: "other".into(),
                    ..account.clone()
                });
            })
            .unwrap();
        let factory = Limited(std::cell::Cell::new(0));
        for id in [4, 4, 5] {
            let result = run_codex_quota(
                &store,
                id,
                exe.to_str().unwrap(),
                &factory,
                &|_, _| true,
                &|| 1_000,
            );
            assert!(matches!(
                result,
                Err(QuotaError::Codex(CodexError::RateLimited))
            ));
        }
        assert_eq!(factory.0.get(), 1);
        assert!(coordination::load_schedule(root, Provider::Codex, 5).is_none());
        let schedule = coordination::load_schedule(root, Provider::Codex, 4).unwrap();
        assert!(schedule.manual_rate_limit_wait(1_000).is_some());
        assert!(cache::read_snapshot(root, Provider::Codex, 4).is_none());
        let bind = || {
            coordination::save_authorizations(
                root,
                &[coordination::Authorization {
                    provider: Provider::Codex,
                    account_id: 4,
                    generation: 1,
                }],
            )
            .unwrap()
        };
        let result = run_codex_quota(
            &store,
            4,
            exe.to_str().unwrap(),
            &factory,
            &|_, _| {
                bind();
                true
            },
            &|| 2_000,
        );
        assert!(matches!(
            result,
            Err(QuotaError::Codex(CodexError::MonitoringActive))
        ));
        let result = run_codex_quota(
            &store,
            4,
            "",
            &factory,
            &|_, _| panic!("already bound"),
            &|| 2_000,
        );
        let Err(error) = result else {
            panic!("bound account accepted a different runtime")
        };
        assert!(error.to_string().contains("立即刷新"));
        assert_eq!(factory.0.get(), 1);
    }

    #[test]
    fn codex_monitor_closes_session_and_sanitizes_errors() {
        for (reply, status) in [
            (
                Some(json!({"id":2,"result":{"account":null}})),
                "needs_auth",
            ),
            (
                Some(json!({"id":2,"result":{"account":{"type":"apiKey"}}})),
                "unsupported",
            ),
            (
                Some(json!({"id":2,"error":{"code":429,"message":"private"}})),
                "rate_limited",
            ),
            (Some(json!({"id":2,"error":{"code":401}})), "needs_auth"),
            (None, "timeout"),
        ] {
            let mut rpc = mock(None, None);
            rpc.replies.truncate(1);
            rpc.replies.extend(reply);
            assert_eq!(monitor_session(&mut rpc, &|| 0, None), failed(status));
            assert!(rpc.closed);
            assert_eq!(rpc.requests.len(), 3);
        }
    }

    #[test]
    fn line_reader_enforces_line_and_total_limits() {
        let data = b"one\r\ntwo\nthree";
        let mut reader = LineReader::new(Cursor::new(data));
        let mut total = 0;
        assert_eq!(
            reader.next_line(16, 64, &mut total).unwrap().unwrap(),
            b"one"
        );
        assert_eq!(
            reader.next_line(16, 64, &mut total).unwrap().unwrap(),
            b"two"
        );
        assert_eq!(
            reader.next_line(16, 64, &mut total).unwrap().unwrap(),
            b"three"
        );
        assert!(reader.next_line(16, 64, &mut total).unwrap().is_none());

        let mut reader = LineReader::new(Cursor::new(b"0123456789\n".as_slice()));
        let mut total = 0;
        assert!(matches!(
            reader.next_line(4, 64, &mut total),
            Err(CodexIoError::TooLarge)
        ));

        let mut reader = LineReader::new(Cursor::new(b"abc\ndef\n".as_slice()));
        let mut total = 0;
        assert_eq!(
            reader.next_line(16, 5, &mut total).unwrap().unwrap(),
            b"abc"
        );
        assert!(matches!(
            reader.next_line(16, 5, &mut total),
            Err(CodexIoError::TooLarge)
        ));
    }

    #[test]
    fn codex_path_validation_rejects_relative_and_wrong_names() {
        assert!(matches!(
            validate_codex_exe("codex.exe"),
            Err(CodexError::RelativeExePath)
        ));
        assert!(matches!(
            validate_codex_exe(r".\codex.exe"),
            Err(CodexError::RelativeExePath)
        ));
        assert!(matches!(
            validate_codex_exe(""),
            Err(CodexError::InvalidExePath)
        ));
        let temp = tempfile::tempdir().unwrap();
        let wrong = temp.path().join("other.exe");
        std::fs::write(&wrong, b"not a real executable").unwrap();
        assert!(matches!(
            validate_codex_exe(wrong.to_str().unwrap()),
            Err(CodexError::NotCodexExe)
        ));
        let missing = temp.path().join("codex.exe");
        assert!(matches!(
            validate_codex_exe(missing.to_str().unwrap()),
            Err(CodexError::ExeNotFile)
        ));
        std::fs::write(&missing, b"not a real executable").unwrap();
        assert_eq!(
            validate_codex_exe(missing.to_str().unwrap()).unwrap(),
            missing
        );
        let parent = temp.path().join("sub").join("..").join("codex.exe");
        assert!(matches!(
            validate_codex_exe(parent.to_str().unwrap()),
            Err(CodexError::InvalidExePath)
        ));
        for device_or_unc in [
            r"\\server\share\codex.exe",
            r"\\?\C:\tmp\codex.exe",
            r"\\.\pipe\codex.exe",
        ] {
            assert!(matches!(
                validate_codex_exe(device_or_unc),
                Err(CodexError::InvalidExePath)
            ));
        }
    }
}
