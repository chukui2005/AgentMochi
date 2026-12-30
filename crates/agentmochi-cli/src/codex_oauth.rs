//! Read-only Codex file login. Never redeem tokens, start a program, or look in
//! another profile if the selected home is unavailable.
use crate::{
    codex,
    coordination::QueryResult,
    local_program,
    runtime_reading::{Identity, LoginCheck},
};
use agentmochi_adapters::{BalanceError, CodexIdentity, Transport, fetch_codex_usage};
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
    ChangedWhileLimited(Option<u64>),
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
        let (report, rejected_token_digest) = {
            let session = Session::inspect(&home, now(), &mut login, Session::capture)?;
            let report = fetch_codex_usage(
                self.transport,
                session.token.as_bytes(),
                CodexIdentity {
                    account_id: &session.account,
                    user_id: &session.user,
                },
            );
            let rejected_token_digest = matches!(report, Err(BalanceError::Unauthorized))
                .then(|| digest::digest(&digest::SHA256, session.token.as_bytes()));
            (report, rejected_token_digest)
        };

        // Codex can atomically replace auth.json during a network request. A
        // new token is fine only when it still represents the same login.
        let observed = now();
        let check = if (self.home)().as_deref() == Some(&home) {
            Session::inspect(&home, observed, &mut login, |token, _| {
                rejected_token_digest.is_some_and(|old| {
                    old.as_ref() != digest::digest(&digest::SHA256, token.as_bytes()).as_ref()
                })
            })
        } else {
            Err(Error::Changed)
        };
        // A failed request can still coincide with a workspace change. Pause
        // the old grant while honoring any service-wide Retry-After as well.
        if matches!(check, Err(Error::Changed | Error::InvalidLogin)) {
            return Err(match report {
                Err(BalanceError::RateLimited {
                    retry_after_seconds,
                }) => Error::ChangedWhileLimited(retry_after_seconds),
                _ => Error::Changed,
            });
        }
        // Only a validated token for the same user and workspace can displace
        // a 401. Wait for the next check instead of retrying without consent.
        let rotated_after_401 = matches!(check, Ok(true));
        if rotated_after_401 {
            return Err(Error::Expired);
        }
        let report = report.map_err(Error::Service)?;
        check?;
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

// Struct deserializers also accept positional arrays. Enforce a JSON object
// at each boundary without allocating a tree containing unneeded secrets.
fn named_object<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    input.deserialize_map(Object(std::marker::PhantomData))
}

fn parse_object<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Error> {
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let value = named_object(&mut parser).map_err(|_| Error::InvalidLogin)?;
    parser.end().map_err(|_| Error::InvalidLogin)?;
    Ok(value)
}

// Borrow directly from the bounded, zeroized input. In particular, do not
// deserialize the refresh token, id_token or profile into owned strings.
#[derive(Deserialize)]
struct AuthFile<'a> {
    auth_mode: Option<&'a str>,
    #[serde(rename = "OPENAI_API_KEY")]
    api_key: Option<&'a str>,
    #[serde(borrow, deserialize_with = "named_object")]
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
    #[serde(
        rename = "https://api.openai.com/auth",
        borrow,
        deserialize_with = "named_object"
    )]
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
    fn capture(token: &str, owner: CodexIdentity<'_>) -> Self {
        Self {
            token: Zeroizing::new(token.into()),
            account: Zeroizing::new(owner.account_id.into()),
            user: Zeroizing::new(owner.user_id.into()),
        }
    }

    // Clear the file before network I/O. Rechecking ownership after the request
    // needs no second owned token or copy of the account identifiers.
    fn inspect<T>(
        home: &Path,
        now: i64,
        login: &mut LoginCheck,
        project: impl FnOnce(&str, CodexIdentity<'_>) -> T,
    ) -> Result<T, Error> {
        let bytes = login_bytes(home)?;
        let file: AuthFile<'_> = parse_object(&bytes)?;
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
        let claims: Claims<'_> = parse_object(&decoded)?;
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
        let owner = CodexIdentity {
            account_id: account,
            user_id: user,
        };
        if !login.matches(Some(owner.user_id), Some(owner.account_id)) {
            return Err(Error::Changed);
        }
        if now < 0 || claims.exp <= now {
            return Err(Error::Expired);
        }
        Ok(project(token, owner))
    }
}
