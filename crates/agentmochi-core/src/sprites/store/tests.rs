use super::*;
use std::sync::atomic::Ordering;

const P: Pack = Pack::Claude;
const FIX: Entry = Entry {
    id: "fixture",
    name: "Fixture",
    provider: None,
    bytes: 5,
    sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
};
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(DIR)).unwrap();
    fs::write(root.path().join(DIR).join(P.filename()), b"prior").unwrap();
    root
}
fn assert_preserved(dir: &Path) {
    assert_eq!(fs::read(dir.join(P.filename())).unwrap(), b"prior");
    assert!(
        fs::read_dir(dir).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(SUFFIX))
    );
}
fn ok_input() -> Result<&'static [u8]> {
    Ok(b"hello")
}

#[test]
fn rejected_content_unavailable_source_and_bad_frame_never_publish() {
    let tmp = fixture();
    let root = tmp.path();
    for bytes in [b"hell".as_slice(), b"hell!", b"helloo", b""] {
        assert_eq!(
            stage(
                root,
                P,
                &FIX,
                &Transfer::default(),
                || Ok(bytes),
                |_, _| panic!()
            ),
            Err(Problem::Invalid)
        );
        assert_preserved(&root.join(DIR));
    }
    for error in [Problem::Network, Problem::Space(10), Problem::Busy] {
        assert_eq!(
            stage::<&[u8]>(
                root,
                P,
                &FIX,
                &Transfer::default(),
                || Err(error),
                |_, _| panic!()
            ),
            Err(error)
        );
        assert_preserved(&root.join(DIR));
    }
    assert_eq!(
        stage(root, P, &FIX, &Transfer::default(), ok_input, |_, _| Err(
            Problem::Invalid
        )),
        Err(Problem::Invalid)
    );
    assert_preserved(&root.join(DIR));
}

#[test]
fn cancellation_at_read_or_just_before_commit_and_concurrent_access() {
    let tmp = fixture();
    let root = tmp.path();
    for early in [false, true] {
        let ctl = Transfer::default();
        assert_eq!(
            stage(
                root,
                P,
                &FIX,
                &ctl,
                || {
                    assert_eq!(cleanup(root), Err(Problem::Busy));
                    assert_eq!(remove(root, P), Err(Problem::Busy));
                    ctl.cancel.store(early, Ordering::Release);
                    ok_input()
                },
                |_, c| {
                    assert!(!early);
                    c.cancel.store(true, Ordering::Release);
                    Ok(())
                }
            ),
            Err(Problem::Cancelled)
        );
        assert_preserved(&root.join(DIR));
    }
}

#[test]
fn short_writes_full_disk_and_interrupted_read_are_not_success() {
    struct Full;
    impl io::Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    struct Lost;
    impl Read for Lost {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::TimedOut.into())
        }
    }
    assert_eq!(
        FIX.copy_verified(ok_input().unwrap(), Full, &Transfer::default()),
        Err(Problem::Space(0))
    );
    let tmp = fixture();
    assert_eq!(
        stage(
            tmp.path(),
            P,
            &FIX,
            &Transfer::default(),
            || Ok(Lost),
            |_, _| panic!()
        ),
        Err(Problem::Network)
    );
    assert_preserved(&tmp.path().join(DIR));
}

#[test]
fn matching_download_is_reused_and_only_one_managed_pack_can_be_removed() {
    let tmp = fixture();
    let root = tmp.path();
    let dir = root.join(DIR);
    let progress = Transfer::default();
    stage(root, P, &FIX, &progress, ok_input, |_, _| Ok(())).unwrap();
    assert_eq!(fs::read(dir.join(P.filename())).unwrap(), b"hello");
    assert_eq!(progress.received.load(Ordering::Acquire), 5);
    stage::<&[u8]>(root, P, &FIX, &progress, || panic!(), |_, _| panic!()).unwrap();
    assert_eq!(inspect(root, P, true).unwrap().state, State::Damaged);
    let custom = root.join("skins").join(P.filename());
    fs::create_dir(root.join("skins")).unwrap();
    fs::write(&custom, b"mine").unwrap();
    fs::write(dir.join(Pack::Kimi.filename()), b"other").unwrap();
    remember(root, P, false).unwrap();
    assert!(inspect(root, P, false).unwrap().seen);
    remove(root, P).unwrap();
    remember(root, P, false).unwrap();
    let current = inspect(root, P, true).unwrap();
    assert!(current.seen && current.ignored && current.state == State::Missing);
    assert_eq!(fs::read(flag_path(&dir, P)).unwrap(), [2]);
    assert_eq!(fs::read(custom).unwrap(), b"mine");
    assert_eq!(fs::read(dir.join(Pack::Kimi.filename())).unwrap(), b"other");
}

#[test]
fn no_storage_created_for_browsing_recovery_touches_only_owned_parts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    assert_eq!(inspect(root, P, false), Ok(Local::default()));
    cleanup(root).unwrap();
    let dir = root.join(DIR);
    assert!(!dir.exists());
    fs::create_dir(&dir).unwrap();
    let ours = dir.join(".amhd-v3-0123456789abcdef.part");
    let other = dir.join(".unrelated.part");
    fs::write(&ours, b"aborted").unwrap();
    fs::write(&other, b"other").unwrap();
    cleanup(root).unwrap();
    assert!(!ours.exists());
    assert!(other.exists());
    fs::create_dir(dir.join(P.filename())).unwrap();
    assert_eq!(remove(root, P), Err(Problem::Storage));
    assert_eq!(inspect(root, P, true), Err(Problem::Storage));
    assert_eq!(
        inspect(Path::new("relative"), P, true),
        Err(Problem::Storage)
    );
}

#[cfg(windows)]
#[test]
fn destination_open_without_share_delete_preserves_old_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = fixture();
    let root = tmp.path();
    let _open = File::options()
        .read(true)
        .share_mode(1)
        .open(root.join(DIR).join(P.filename()))
        .unwrap();
    assert_eq!(
        stage(root, P, &FIX, &Transfer::default(), ok_input, |_, _| Ok(())),
        Err(Problem::Storage)
    );
    assert_preserved(&root.join(DIR));
    assert!(remove(root, P).is_err());
    assert!(!inspect(root, P, false).unwrap().ignored);
}

#[test]
fn redirected_directory_and_file_are_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let link = root.join(DIR);
    #[cfg(windows)]
    {
        // A directory junction also works without developer-mode symlink privileges.
        use std::os::windows::process::CommandExt;
        let status=std::process::Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-Command","New-Item -ItemType Junction -Path $env:MOCHI_TEST_LINK -Target $env:MOCHI_TEST_TARGET -ErrorAction Stop | Out-Null"])
            .env("MOCHI_TEST_LINK",&link).env("MOCHI_TEST_TARGET",outside.path())
            .creation_flags(0x08000000).status().unwrap();
        assert!(status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    assert_eq!(remove(root, P), Err(Problem::Storage));
    assert!(playback(root, P).is_none());
    assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
}
