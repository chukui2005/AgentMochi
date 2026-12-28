#![cfg(windows)]
use agentmochi_core::{credentials::*, model::*};
use std::fs;

fn account() -> Account {
    Account {
        id: 7,
        provider: Provider::Kimi,
        alias: "示例".into(),
        enabled: true,
    }
}

#[test]
fn cancellation_does_not_touch_input_or_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("absent");
    let result = AuthorizedCredential::request(&root, &account(), |_| false)
        .and_then(|cred| cred.save(|| panic!("input must not be read")));
    assert_eq!(result, Err(CredentialError::Cancelled));
    assert!(!root.exists());
    let disabled = Account {
        enabled: false,
        ..account()
    };
    assert!(matches!(
        AuthorizedCredential::request(&root, &disabled, |_| panic!()),
        Err(CredentialError::Disabled)
    ));
}

#[test]
fn dpapi_round_trip_tampering_and_plaintext_rejection() {
    let tmp = tempfile::tempdir().unwrap();
    let cred = AuthorizedCredential::request(tmp.path(), &account(), |_| true).unwrap();
    let sample = "fictional-test-12345";
    cred.save(|| Ok(sample.into())).unwrap();
    let path = tmp.path().join("credentials/7.dpapi");
    let mut sealed = fs::read(&path).unwrap();
    assert!(!sealed.windows(sample.len()).any(|w| w == sample.as_bytes()));
    assert_eq!(cred.save(|| Ok(" ".into())), Err(CredentialError::Input));
    cred.with_secret(|s| assert_eq!(s, sample.as_bytes()))
        .unwrap();
    sealed[0] ^= 1;
    for bad in [&sealed[..], sample.as_bytes(), b""] {
        fs::write(&path, bad).unwrap();
        assert_eq!(
            cred.with_secret::<()>(|_| panic!("unexpected decryption")),
            Err(CredentialError::Protection)
        );
        assert_eq!(fs::read(&path).unwrap(), bad);
    }
}

#[test]
fn invalid_replacements_and_oversized_files_fail_before_use() {
    use agentmochi_core::accounts::MAX_API_KEY_BYTES;
    let tmp = tempfile::tempdir().unwrap();
    let cred = AuthorizedCredential::request(tmp.path(), &account(), |_| true).unwrap();
    let valid = "x".repeat(MAX_API_KEY_BYTES);
    cred.save(|| Ok(valid.clone())).unwrap();
    let path = tmp.path().join("credentials/7.dpapi");
    let before = fs::read(&path).unwrap();
    for invalid in [
        String::new(),
        "x".repeat(MAX_API_KEY_BYTES + 1),
        "token\r\ninjected".into(),
        "token with spaces".into(),
        "bad\u{7f}".into(),
        "token🔒".into(),
    ] {
        assert_eq!(cred.save(|| Ok(invalid)), Err(CredentialError::Input));
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    cred.with_secret(|key| assert_eq!(key, valid.as_bytes()))
        .unwrap();
    fs::File::create(path)
        .unwrap()
        .set_len(64 * 1024 + 1)
        .unwrap();
    assert_eq!(
        cred.with_secret::<()>(|_| panic!("oversized file reached callback")),
        Err(CredentialError::Protection)
    );
}

#[test]
fn copied_ciphertext_cannot_be_used_for_another_account_or_provider() {
    let tmp = tempfile::tempdir().unwrap();
    let authorize = |a| AuthorizedCredential::request(tmp.path(), &a, |_| true).unwrap();
    authorize(account()).save(|| Ok("example".into())).unwrap();
    let dir = tmp.path().join("credentials");
    fs::copy(dir.join("7.dpapi"), dir.join("8.dpapi")).unwrap();
    for other in [
        Account { id: 8, ..account() },
        Account {
            provider: Provider::Deepseek,
            ..account()
        },
    ] {
        assert_eq!(
            authorize(other).with_secret(|_| ()),
            Err(CredentialError::Protection)
        );
    }
}
