//! Read-only Codex file login. Never redeem tokens, start a program, or look in
//! another profile if the selected home is unavailable.
use crate::{
    codex,
    coordination::QueryResult,
    local_program,
    runtime_reading::{Identity, LoginCheck},
};
use agentmochi_adapters::{BalanceError, Transport, fetch_codex_usage};
use agentmochi_core::model::Provider;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::digest;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const MAX_LOGIN_BYTES: usize = 64 * 1024;

#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    codex_oauth_home: [u8; 32],
    identity: Identity,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Unavailable,
    InvalidLogin,
    Expired,
    Changed,
    NoReading,
    Service(BalanceError),
}

#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    pub(crate) transport: &'a dyn Transport,
    pub(crate) home: &'a dyn Fn() -> Option<PathBuf>,
}

fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(home) => Some(home.into()),
        None => std::env::home_dir().map(|p| p.join(".codex")),
    }
}

impl<'a> Reader<'a> {
    pub(crate) fn new(transport: &'a dyn Transport) -> Self {
        Self {
            transport,
            home: &codex_home,
        }
    }

    pub(crate) fn read(
        &self,
        expected: Option<Binding>,
        now: &dyn Fn() -> i64,
    ) -> Result<(QueryResult, Binding), Error> {
        let home = (self.home)().ok_or(Error::Unavailable)?;
        let source = digest::digest(&digest::SHA256, home.as_os_str().as_encoded_bytes());
        let mut codex_oauth_home = [0; 32];
        codex_oauth_home.copy_from_slice(source.as_ref());
        if expected.is_some_and(|old| old.codex_oauth_home != codex_oauth_home) {
            return Err(Error::Changed);
        }
        let mut login = LoginCheck::new(Provider::Codex, expected.map(|old| old.identity));
        let report = {
            let session = Session::inspect(&home, now(), &mut login, Session::capture)?;
            fetch_codex_usage(
                self.transport,
                session.token.as_bytes(),
                &session.account,
                &session.user,
            )
            .map_err(Error::Service)?
        };

        // Codex can atomically replace auth.json during a network request. A
        // new token is fine only when it still represents the same login.
        if (self.home)().as_deref() != Some(&home) {
            return Err(Error::Changed);
        }
        let observed = now();
        Session::inspect(&home, observed, &mut login, |_, _, _| ())?;
        let (result, identity) = codex::verified_reading(login, report, observed);
        Ok((
            result,
            Binding {
                codex_oauth_home,
                identity: identity.ok_or(Error::NoReading)?,
            },
        ))
    }
}

// Borrow directly from the bounded, zeroized input. In particular, do not
// deserialize the refresh token, id_token or profile into owned strings.
#[derive(Deserialize)]
struct AuthFile<'a> {
    auth_mode: Option<&'a str>,
    #[serde(rename = "OPENAI_API_KEY")]
    api_key: Option<&'a str>,
    #[serde(borrow)]
    tokens: Tokens<'a>,
}

#[derive(Deserialize)]
struct Tokens<'a> {
    access_token: &'a str,
    account_id: Option<&'a str>,
}

#[derive(Deserialize)]
struct Claims<'a> {
    exp: i64,
    iss: Option<&'a str>,
    sub: Option<&'a str>,
    #[serde(rename = "https://api.openai.com/auth", borrow)]
    auth: ChatGpt<'a>,
}

#[derive(Deserialize)]
struct ChatGpt<'a> {
    chatgpt_account_id: Option<&'a str>,
    chatgpt_user_id: Option<&'a str>,
    user_id: Option<&'a str>,
    chatgpt_account_is_fedramp: Option<bool>,
}

struct Session {
    token: Zeroizing<String>,
    account: Zeroizing<String>,
    user: Zeroizing<String>,
}

fn file_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::InvalidInput => Error::InvalidLogin,
        _ => Error::Unavailable,
    }
}

fn login_bytes(home: &Path) -> Result<Zeroizing<Vec<u8>>, Error> {
    local_program::directory(home).map_err(file_error)?;
    let path = home.join("auth.json");
    let meta = local_program::regular_file(&path).map_err(file_error)?;
    if meta.len() > MAX_LOGIN_BYTES as u64 {
        return Err(Error::InvalidLogin);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(file_error)?;
    if !file.metadata().map_err(file_error)?.is_file() {
        return Err(Error::InvalidLogin);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_LOGIN_BYTES + 1));
    file.take((MAX_LOGIN_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(file_error)?;
    if bytes.len() > MAX_LOGIN_BYTES {
        return Err(Error::InvalidLogin);
    }
    Ok(bytes)
}

impl Session {
    fn capture(token: &str, account: &str, user: &str) -> Self {
        Self {
            token: Zeroizing::new(token.into()),
            account: Zeroizing::new(account.into()),
            user: Zeroizing::new(user.into()),
        }
    }

    // Clear the file before network I/O. Rechecking ownership after the request
    // needs no second owned token or copy of the account identifiers.
    fn inspect<T>(
        home: &Path,
        now: i64,
        login: &mut LoginCheck,
        project: impl FnOnce(&str, &str, &str) -> T,
    ) -> Result<T, Error> {
        let bytes = login_bytes(home)?;
        let file: AuthFile<'_> = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidLogin)?;
        if !matches!(file.auth_mode, None | Some("chatgpt")) || file.api_key.is_some() {
            return Err(Error::InvalidLogin);
        }
        let tokens = file.tokens;
        // Claims only guard routing, ownership and expiry. The server authenticates
        // the unmodified bearer. No JWT field may choose the destination.
        let token = tokens.access_token;
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::InvalidLogin);
        };
        if [header, payload, signature].iter().any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        }) {
            return Err(Error::InvalidLogin);
        }
        let decoded = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(payload)
                .map_err(|_| Error::InvalidLogin)?,
        );
        let claims: Claims<'_> =
            serde_json::from_slice(&decoded).map_err(|_| Error::InvalidLogin)?;
        if claims
            .iss
            .is_some_and(|iss| iss.trim_end_matches('/') != "https://auth.openai.com")
            || claims.auth.chatgpt_account_is_fedramp == Some(true)
        {
            return Err(Error::InvalidLogin);
        }
        let account = claims
            .auth
            .chatgpt_account_id
            .or(tokens.account_id)
            .ok_or(Error::InvalidLogin)?;
        if tokens.account_id.is_some_and(|id| id != account) {
            return Err(Error::Changed);
        }
        let user = claims
            .auth
            .chatgpt_user_id
            .or(claims.auth.user_id)
            .or(claims.sub)
            .ok_or(Error::Changed)?;
        if !login.matches(Some(user), Some(account)) {
            return Err(Error::Changed);
        }
        if now < 0 || claims.exp <= now {
            return Err(Error::Expired);
        }
        Ok(project(token, account, user))
    }
}
