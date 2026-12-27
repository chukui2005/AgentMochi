//! Codex 本地 app-server 单次额度读取。
//!
//! 仅在用户于交互终端或设置中确认后，用绝对 codex.exe 路径无 shell 启动 app-server，
//! 通过 stdio JSON-RPC 读取额度。不读取凭据或日志，不保存路径或原始响应。

use agentmochi_adapters::{CodexQuotaReport, parse_codex_rate_limits};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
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

use crate::quota::{CODEX_SOURCE, QuotaDetail, QuotaError, QuotaOutput};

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
    let result = run_session(connection, timeout);
    connection.shutdown();
    result
}

fn run_session(
    connection: &mut dyn CodexConnection,
    timeout: Duration,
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
    let account_request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "account/read",
        "params": {"refreshToken": false}
    });
    send_json(connection, &account_request, deadline)?;
    let account_result = wait_response(connection, 2, deadline)?;
    match account_state(&account_result)? {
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
    let report = parse_codex_rate_limits(&result).map_err(|_| CodexError::NoUsableData)?;
    Ok(CodexQuotaOutcome::Limits(report))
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
        if object.get("error").is_some_and(|error| !error.is_null()) {
            return Err(CodexError::Protocol);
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
    let exe = validate_codex_exe(codex_exe).map_err(QuotaError::Codex)?;
    if !confirm(account, &exe) {
        return Err(QuotaError::Cancelled);
    }
    let mut connection = factory.connect(&exe).map_err(QuotaError::Codex)?;
    let outcome = query_codex(
        &mut *connection,
        Duration::from_secs(CODEX_TOTAL_TIMEOUT_SECONDS),
    )
    .map_err(QuotaError::Codex)?;
    let refresh_seconds = config.refresh_seconds;
    match outcome {
        CodexQuotaOutcome::Limits(report) => {
            let now_unix = now();
            let expires = now_unix.saturating_add(i64::from(refresh_seconds).saturating_mul(2));
            let CodexQuotaReport { windows, credits } = report;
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
    use std::io::Cursor;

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
