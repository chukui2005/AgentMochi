//! Local DPAPI storage. A caller must explicitly authorize each operation.
use crate::{accounts::valid_api_key, config::atomic_write, model::Account};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CredentialError {
    #[error("账号未启用")]
    Disabled,
    #[error("已取消，未访问凭据")]
    Cancelled,
    #[error("密钥输入无效，请使用不含空格的可见 ASCII 字符，最长 16 KiB")]
    Input,
    #[error("无法访问本地凭据文件")]
    Storage,
    #[error("Windows 无法保护或解密此凭据，请在当前账号下重新输入")]
    Protection,
}

type Result<T> = std::result::Result<T, CredentialError>;

// Includes space for DPAPI metadata. Bound the read itself even if the file
// is replaced or grows between validation and access.
const MAX_SEALED_KEY_BYTES: usize = 64 * 1024;

/// No filesystem access occurs until consent has been obtained.
pub struct AuthorizedCredential {
    file: PathBuf,
    binding: Vec<u8>,
}

impl AuthorizedCredential {
    pub fn request(
        root: &Path,
        account: &Account,
        confirm: impl FnOnce(&Account) -> bool,
    ) -> Result<Self> {
        if !account.enabled || account.id == 0 {
            return Err(CredentialError::Disabled);
        }
        if !confirm(account) {
            return Err(CredentialError::Cancelled);
        }
        let binding = serde_json::to_vec(&("AgentMochi/v1", account.provider, account.id))
            .map_err(|_| CredentialError::Protection)?;
        Ok(Self {
            file: root
                .join("credentials")
                .join(format!("{}.dpapi", account.id)),
            binding,
        })
    }

    pub fn save(&self, read: impl FnOnce() -> std::io::Result<String>) -> Result<()> {
        let secret = Zeroizing::new(read().map_err(|_| CredentialError::Input)?);
        if !valid_api_key(secret.as_bytes()) {
            return Err(CredentialError::Input);
        }
        let sealed = dpapi(secret.as_bytes(), &self.binding, Operation::Protect)?;
        if sealed.len() > MAX_SEALED_KEY_BYTES {
            return Err(CredentialError::Protection);
        }
        atomic_write(&self.file, &sealed).map_err(|_| CredentialError::Storage)
    }

    // Limit the lifetime of the plaintext to this callback.
    pub fn with_secret<T>(&self, use_secret: impl FnOnce(&[u8]) -> T) -> Result<T> {
        let mut sealed = Vec::new();
        fs::File::open(&self.file)
            .and_then(|file| {
                file.take(MAX_SEALED_KEY_BYTES as u64 + 1)
                    .read_to_end(&mut sealed)
            })
            .map_err(|_| CredentialError::Storage)?;
        if sealed.len() > MAX_SEALED_KEY_BYTES {
            return Err(CredentialError::Protection);
        }
        let secret = dpapi(&sealed, &self.binding, Operation::Unprotect)?;
        if !valid_api_key(&secret) {
            return Err(CredentialError::Input);
        }
        Ok(use_secret(&secret))
    }
}

/// Additional entropy binds a relay credential to one site, account and
/// immutable mapping. The caller stores the sealed blob with that mapping.
pub fn seal_relay(binding: &[u8], secret: &[u8]) -> Result<Vec<u8>> {
    let mut scope = b"AgentMochi/relay/v1/".to_vec();
    scope.extend_from_slice(binding);
    dpapi(secret, &scope, Operation::Protect).map(|bytes| bytes.to_vec())
}
pub fn open_relay<T>(binding: &[u8], sealed: &[u8], apply: impl FnOnce(&[u8]) -> T) -> Result<T> {
    let mut scope = b"AgentMochi/relay/v1/".to_vec();
    scope.extend_from_slice(binding);
    let value = dpapi(sealed, &scope, Operation::Unprotect)?;
    Ok(apply(&value))
}

/// Protect the confirmed executable and login binding separately from API keys.
pub fn seal_runtime(binding: &[u8], value: &[u8]) -> Result<Vec<u8>> {
    let mut scope = b"AgentMochi/runtime/v1/".to_vec();
    scope.extend_from_slice(binding);
    dpapi(value, &scope, Operation::Protect).map(|bytes| bytes.to_vec())
}
pub fn open_runtime<T>(binding: &[u8], sealed: &[u8], apply: impl FnOnce(&[u8]) -> T) -> Result<T> {
    let mut scope = b"AgentMochi/runtime/v1/".to_vec();
    scope.extend_from_slice(binding);
    let value = dpapi(sealed, &scope, Operation::Unprotect)?;
    Ok(apply(&value))
}

enum Operation {
    Protect,
    Unprotect,
}

fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: data
            .len()
            .try_into()
            .map_err(|_| CredentialError::Protection)?,
        pbData: data.as_ptr().cast_mut(),
    })
}

fn dpapi(data: &[u8], binding: &[u8], op: Operation) -> Result<Zeroizing<Vec<u8>>> {
    if data.is_empty() {
        return Err(CredentialError::Protection);
    }
    let input = blob(data)?;
    let entropy = blob(binding)?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both borrowed blobs live for the call and are input-only.
    // Null optional arguments omit description, reserved data and UI.
    let ok = unsafe {
        match op {
            Operation::Protect => CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            ),
            Operation::Unprotect => CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            ),
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err(CredentialError::Protection);
    }
    // SAFETY: successful DPAPI calls return a unique LocalAlloc buffer of cbData bytes.
    let result = unsafe {
        let bytes = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(out.pbData.cast());
        copy
    };
    if result.is_empty() {
        return Err(CredentialError::Protection);
    }
    Ok(result)
}
