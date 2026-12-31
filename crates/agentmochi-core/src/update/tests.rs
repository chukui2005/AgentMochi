use super::*;
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
fn signed() -> (Signed, Vec<u8>, Vec<u8>) {
    signed_for("0.0.25", "development")
}
pub(super) fn signed_for(release: &str, channel: &str) -> (Signed, Vec<u8>, Vec<u8>) {
    let body = vec![42u8; 123456];
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap();
    let hash = digest::digest(&digest::SHA256, &body)
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    let item = Item {
        size: body.len() as u64,
        sha256: hash,
    };
    let m = Manifest {
        schema: 1,
        version: release.into(),
        platform: "windows-x64".into(),
        channel: channel.into(),
        portable: item.clone(),
        installer: item,
    };
    let raw = serde_json::to_vec(&m).unwrap();
    let signature = pair.sign(&raw);
    (
        Signed::new(raw, signature.as_ref().to_vec()).unwrap(),
        pair.public_key().as_ref().to_vec(),
        body,
    )
}
#[test]
fn stable_channel_cannot_be_substituted_even_by_a_signed_compatibility_manifest() {
    for (v, channel) in [
        ("0.1.0", "development"),
        ("0.0.24", "stable"),
        ("1.2.3", "beta"),
    ] {
        let (s, pin, _) = signed_for(v, channel);
        assert_eq!(s.verified_with(&pin).unwrap_err(), Issue::Manifest);
    }
    let (s, pin, _) = signed_for("0.1.0", "stable");
    s.verified_with(&pin)
        .unwrap()
        .accepts("0.1.0", "0.1.0")
        .unwrap();
    let (old, pin, _) = signed_for("0.0.24", "development");
    assert_eq!(
        old.verified_with(&pin).unwrap().accepts("0.0.24", CURRENT),
        Err(Issue::Downgrade)
    );
}
#[test]
fn signed_payload_rejects_any_tamper_key_substitution_or_replay() {
    let (mut s, pin, _) = signed();
    let r = s.verified_with(&pin).unwrap();
    r.accepts("0.0.25", "0.0.20").unwrap();
    assert_eq!(r.accepts("0.0.26", "0.0.20"), Err(Issue::Manifest));
    assert_eq!(r.accepts("0.0.25", "0.0.26"), Err(Issue::Downgrade));
    assert_eq!(s.verified().unwrap_err(), Issue::Signature);
    s.payload.push(' ');
    assert_eq!(s.verified_with(&pin).unwrap_err(), Issue::Signature);
    s.payload.pop();
    s.signature[17] ^= 1;
    assert_eq!(s.verified_with(&pin).unwrap_err(), Issue::Signature);
    assert!(Signed::new(vec![1; 4097], vec![0; 64]).is_err());
    for bad in [
        "1",
        "a.b.c",
        "1.2.3.4",
        "1.2.-3",
        "1.02.3",
        "1.1.3333333",
        "../dir",
        "1.0.20/../file",
    ] {
        assert!(version(bad).is_err());
        assert!(Artifact::Installer.name(bad).is_err());
    }
}
#[test]
fn cancelled_corrupt_and_truncated_downloads_leave_no_partial_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (meta, pin, mut bytes) = signed();
    let r = meta.verified_with(&pin).unwrap();
    let k = Artifact::Portable;
    let stop = AtomicBool::new(true);
    assert_eq!(
        r.stage(dir, k, bytes.as_slice(), &stop),
        Err(Issue::Cancelled)
    );
    stop.store(false, Ordering::Release);
    assert_eq!(r.stage(dir, k, &bytes[1..], &stop), Err(Issue::Package));
    bytes[9] ^= 1;
    assert_eq!(
        r.stage(dir, k, bytes.as_slice(), &stop),
        Err(Issue::Package)
    );
    bytes[9] ^= 1;
    bytes.push(22);
    assert_eq!(
        r.stage(dir, k, bytes.as_slice(), &stop),
        Err(Issue::Package)
    );
    bytes.pop();
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    struct Cancels<'a>(&'a AtomicBool);
    impl Read for Cancels<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.store(true, Ordering::Release);
            buf[0] = 42;
            Ok(1)
        }
    }
    assert_eq!(
        r.stage(dir, k, Cancels(&stop), &stop),
        Err(Issue::Cancelled)
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    stop.store(false, Ordering::Release);
    let file = r.stage(dir, k, bytes.as_slice(), &stop).unwrap();
    assert_eq!(fs::read(&file).unwrap(), bytes);
    fs::write(&file, b"unrelated").unwrap();
    assert_eq!(
        r.stage(dir, k, bytes.as_slice(), &stop),
        Err(Issue::Package)
    );
    assert_eq!(fs::read(&file).unwrap(), b"unrelated");
}
#[test]
fn installed_defaults_preserve_opt_out_and_reject_unreadable_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(!load(root).unwrap().automatic);
    initialize_managed(root).unwrap();
    assert!(automatic_due(root, 100));
    set_automatic(root, false).unwrap();
    initialize_managed(root).unwrap();
    assert!(!automatic_due(root, 100));
    let path = root.join("updates.json");
    fs::write(&path, b"damaged").unwrap();
    initialize_managed(root).unwrap();
    assert!(!automatic_due(root, 100));
    assert_eq!(load(root), Err(Issue::Storage));
    assert_eq!(fs::read(path).unwrap(), b"damaged");
}

#[test]
fn only_one_package_writer_while_preferences_remain_editable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lock = download_lock(root).unwrap();
    assert!(matches!(download_lock(root), Err(Issue::Busy)));
    assert!(!set_automatic(root, false).unwrap().automatic);
    drop(lock);
    assert!(download_lock(root).is_ok());
}

#[test]
fn cached_newer_installer_is_verified_again_every_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let stop = AtomicBool::new(false);
    let (meta, key, mut bytes) = signed_for("99.0.1", "stable");
    let release = meta.verified_with(&key).unwrap();
    release
        .stage(root, Artifact::Portable, &bytes[..], &stop)
        .unwrap();
    assert_eq!(release.cached_installer(root, &stop), Ok(None));
    let file = release
        .stage(root, Artifact::Installer, &bytes[..], &stop)
        .unwrap();
    let restored = meta
        .verified_with(&key)
        .unwrap()
        .cached_installer(root, &stop)
        .unwrap();
    let mut info = Info {
        managed: true,
        automatic: true,
        latest: Some("99.0.1".into()),
        ..Default::default()
    };
    assert!(info.should_prepare());
    info.downloaded = restored;
    assert!(info.offer_install() && !info.should_prepare());
    info.automatic = false;
    assert!(info.offer_install());
    info.managed = false;
    assert!(!info.offer_install());
    bytes[0] ^= 1;
    fs::write(&file, &bytes).unwrap();
    assert_eq!(release.cached_installer(root, &stop), Err(Issue::Package));
    stop.store(true, Ordering::Release);
    assert_eq!(release.cached_installer(root, &stop), Err(Issue::Cancelled));
    stop.store(false, Ordering::Release);
    fs::remove_file(file).unwrap();
    assert_eq!(release.cached_installer(root, &stop), Ok(None));
    let (meta, key, same) = signed_for(CURRENT, "stable");
    let release = meta.verified_with(&key).unwrap();
    release
        .stage(root, Artifact::Installer, &same[..], &stop)
        .unwrap();
    assert_eq!(release.cached_installer(root, &stop), Ok(None));
}

#[test]
fn opt_in_is_explicit_rate_limited_and_can_be_revoked() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let cancel = AtomicBool::new(false);
    let now = 2_000_000;
    assert!(!automatic_due(root, now));
    assert_eq!(
        check(root, Policy::Scheduled, now, &cancel, || panic!()).unwrap(),
        Info::default()
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    assert!(set_automatic(root, true).unwrap().automatic);
    assert!(automatic_due(root, now));
    let (untrusted, _, _) = signed();
    assert_eq!(
        check(root, Policy::Scheduled, now, &cancel, || Ok((
            "0.0.25".into(),
            untrusted
        ))),
        Err(Issue::Signature)
    );
    assert!(!automatic_due(root, now + 86399));
    assert!(automatic_due(root, now + 86400));
    assert_eq!(load(root).unwrap().check_error, Some(Issue::Signature));
    assert!(load(root).unwrap().latest.is_none());
    assert!(!set_automatic(root, false).unwrap().automatic);
    assert!(!automatic_due(root, now + 86400));
    assert_eq!(
        check(root, Policy::Manual, now, &cancel, || Err(Issue::Network)),
        Err(Issue::Network)
    );
    cancel.store(true, Ordering::Release);
    assert_eq!(
        check(root, Policy::Manual, now, &cancel, || panic!()),
        Err(Issue::Cancelled)
    );
    assert!(!load(root).unwrap().automatic);
}

#[test]
fn scheduled_cancellation_keeps_the_daily_interval_but_does_not_report_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let stop = AtomicBool::new(false);
    let now = 1_800_000_000;
    set_automatic(root, true).unwrap();
    let result = check(root, Policy::Scheduled, now, &stop, || {
        stop.store(true, Ordering::Release);
        Err(Issue::Cancelled)
    });
    assert_eq!(result, Err(Issue::Cancelled));
    let view = load(root).unwrap();
    assert!(view.incomplete);
    assert!(view.check_error.is_none());
    assert!(!automatic_due(root, now + 86_399));
    assert!(automatic_due(root, now + 86_400));
}

#[test]
fn cancelling_the_next_daily_check_keeps_the_last_completed_check_result() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let stop = AtomicBool::new(false);
    let now = 1_800_000_000;
    let last = Issue::FallbackUnavailable(Some(now + 120));
    assert_eq!(
        check(root, Policy::Manual, now, &stop, || Err(last)),
        Err(last)
    );
    set_automatic(root, true).unwrap();
    let path = root.join("updates-error.json");
    let before = fs::read(&path).unwrap();
    #[cfg(windows)]
    let _reader = hold_diagnostic(&path, FILE_SHARE_READ);
    assert_eq!(
        check(root, Policy::Scheduled, now + 1, &stop, || Err(
            Issue::Cancelled
        )),
        Err(Issue::Cancelled)
    );
    assert_eq!(load(root).unwrap().check_error, Some(last));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!automatic_due(root, now + 2));
}

#[cfg(windows)]
fn hold_diagnostic(path: &Path, share_mode: u32) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    fs::File::options()
        .read(true)
        .share_mode(share_mode)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn latest_error_survives_alternating_read_locks_on_the_two_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let stop = AtomicBool::new(false);
    let later = 1_800_086_402;
    let last = Issue::FallbackUnavailable(Some(later));
    set_automatic(root, true).unwrap();
    assert_eq!(
        check(root, Policy::Manual, later - 120, &stop, || Err(last)),
        Err(last)
    );
    let primary = root.join("updates-error.json");
    let pending = root.join("updates-error-pending.json");
    let reader = hold_diagnostic(&primary, FILE_SHARE_READ);
    let (untrusted, _, _) = signed();
    assert_eq!(
        check(root, Policy::Scheduled, later, &stop, || Ok((
            CURRENT.into(),
            untrusted
        ))),
        Err(Issue::Signature)
    );
    assert_eq!(load(root).unwrap().check_error, Some(Issue::Signature));
    drop(reader);
    for (file, share, at, issue) in [
        (&pending, FILE_SHARE_READ, later + 1, Issue::Forbidden),
        (&primary, FILE_SHARE_READ, later + 2, Issue::Location),
        (&pending, 0, later + 3, Issue::Network),
        (&primary, 0, later + 4, Issue::Signature),
    ] {
        let reader = hold_diagnostic(file, share);
        assert_eq!(
            check(root, Policy::Manual, at, &stop, || Err(issue)),
            Err(issue)
        );
        assert_eq!(load(root).unwrap().check_error, Some(issue));
        drop(reader);
        assert_eq!(load(root).unwrap().check_error, Some(issue));
    }
}

#[test]
fn cancelling_after_clock_rewind_preserves_the_most_recent_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let stop = AtomicBool::new(false);
    set_automatic(root, true).unwrap();
    for (policy, at, issue) in [
        (Policy::Scheduled, 200_000, Issue::Network),
        (Policy::Manual, 200_001, Issue::Forbidden),
        (Policy::Scheduled, 1, Issue::Cancelled),
    ] {
        assert_eq!(check(root, policy, at, &stop, || Err(issue)), Err(issue));
    }
    assert_eq!(load(root).unwrap().check_error, Some(Issue::Forbidden));
    assert!(!automatic_due(root, 2));
}

#[test]
fn manual_errors_survive_reopen_without_authorizing_requests_or_changing_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cancel = AtomicBool::new(false);
    for failure in [
        Issue::RateLimited(Some(1800000012)),
        Issue::FallbackUnavailable(Some(1800000012)),
        Issue::Forbidden,
        Issue::Network,
    ] {
        assert_eq!(
            check(root, Policy::Manual, 1800000000, &cancel, || Err(failure)),
            Err(failure)
        );
        assert_eq!(load(root).unwrap().check_error, Some(failure));
        assert_eq!(
            set_automatic(root, false).unwrap().check_error,
            Some(failure)
        );
        assert!(!automatic_due(root, 1800000100));
        assert!(matches!(selected(root, "1.2.3"), Err(Issue::NotFound)));
    }
    fs::write(root.join("updates-error.json"), b"not metadata").unwrap();
    assert_eq!(load(root).unwrap(), Info::default());
}

#[test]
fn damaged_policy_never_turns_on_network() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("updates.json"),
        br#"{"automatic":true,"mirror":"https://example.org"}"#,
    )
    .unwrap();
    assert!(!automatic_due(tmp.path(), 2000000));
    assert_eq!(load(tmp.path()), Err(Issue::Storage));
}

#[test]
fn untrusted_cached_offer_disables_scheduling_but_does_not_block_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (fake, _, _) = signed();
    fs::write(
        root.join("updates.json"),
        serde_json::to_vec(&serde_json::json!({
            "automatic":true,"attempted":1,"checked":1,"offer":fake
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(load(root), Err(Issue::Signature));
    assert!(!automatic_due(root, 200000));
    let cancel = AtomicBool::new(false);
    assert_eq!(
        check(root, Policy::Scheduled, 200000, &cancel, || panic!()),
        Err(Issue::Signature)
    );
    assert_eq!(
        check(root, Policy::Manual, 200000, &cancel, || Err(
            Issue::Network
        )),
        Err(Issue::Network)
    );
    assert_eq!(set_automatic(root, false).unwrap(), Info::default());
    assert_eq!(load(root).unwrap(), Info::default());
    assert!(matches!(selected(root, "0.0.25"), Err(Issue::NotFound)));
}
