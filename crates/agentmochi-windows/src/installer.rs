//! Hand off only a freshly verified installer for the registered user app.
use agentmochi_core::update::{Artifact, CURRENT, Issue, Release, Result, cancelled, version};
use std::{
    fs::File,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{self, Command, Stdio},
    ptr::{null, null_mut},
    sync::atomic::AtomicBool,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::{
        Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW},
        Threading::{CREATE_NO_WINDOW, CreateEventW, SetEvent, WaitForMultipleObjects},
        WindowsProgramming::GetPrivateProfileStringW,
    },
};
use windows_sys::core::w;

fn registration(name: &str) -> Option<String> {
    let mut data = [0u8; 2048];
    let mut bytes = size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\AgentMochi"),
            crate::wide(name).as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    crate::autostart::decode_reg_sz(data.get(..bytes as usize)?)
}

fn matches_installation(exe: &Path, location: &Path) -> bool {
    if !location.is_absolute() || exe != location.join("agentmochi.exe") {
        return false;
    }
    let ini: Vec<_> = location
        .join("AgentMochi-install.ini")
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    [
        ("Id", "chukui2005.AgentMochi"),
        ("Mode", "user"),
        ("Version", CURRENT),
    ]
    .into_iter()
    .all(|(key, expected)| {
        let mut buf = [0u16; 128];
        let n = unsafe {
            GetPrivateProfileStringW(
                w!("Install"),
                crate::wide(key).as_ptr(),
                null(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                ini.as_ptr(),
            )
        };
        buf[..n as usize]
            .iter()
            .copied()
            .eq(expected.encode_utf16())
    })
}

/// A portable copy, including one running alongside an installation, is ineligible.
pub fn registered() -> bool {
    let (Ok(exe), Some(dir)) = (std::env::current_exe(), registration("InstallLocation")) else {
        return false;
    };
    registration("DisplayVersion").as_deref() == Some(CURRENT)
        && registration("Publisher").as_deref() == Some("chukui2005")
        && matches_installation(&exe, Path::new(&dir))
}

// Deny rename/deletion of the download directories and replacement/writes
// to the image from before hashing until setup acknowledges the handoff.
fn guard(path: &Path, directory: bool) -> Result<File> {
    let mut options = File::options();
    if directory {
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    } else {
        options
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|_| Issue::Storage)?;
    let metadata = file.metadata().map_err(|_| Issue::Storage)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.is_dir() != directory
    {
        return Err(Issue::Package);
    }
    Ok(file)
}

/// Only on a user-requested retry. Preserve a damaged file under a unique
/// non-executable name, never follow a link or overwrite another file.
pub fn isolate_damaged(package: &Release, dir: &Path, cancel: &AtomicBool) -> Result<()> {
    if !dir.try_exists().map_err(|_| Issue::Storage)? {
        return Ok(());
    }
    let _parent = guard(dir.parent().ok_or(Issue::Storage)?, true)?;
    let _directory = guard(dir, true)?;
    match package.cached_installer(dir, cancel) {
        Err(Issue::Package) => {}
        result => return result.map(|_| ()),
    }
    let file = dir.join(package.name(Artifact::Installer)?);
    let _image = guard(&file, false)?;
    cancelled(cancel)?;
    let rejected = tempfile::Builder::new()
        .prefix("invalid-")
        .tempdir_in(dir)
        .map_err(|_| Issue::Storage)?;
    drop(_image);
    std::fs::rename(file, rejected.path().join("installer.invalid")).map_err(|_| Issue::Storage)?;
    let _ = rejected.keep();
    Ok(())
}

pub fn start(package: &Release, dir: &Path, cancel: &AtomicBool) -> Result<()> {
    if version(package.version())? <= version(CURRENT)? {
        return Err(Issue::Downgrade);
    }
    if !registered() {
        return Err(Issue::Installer);
    }
    let _parent = guard(dir.parent().ok_or(Issue::Storage)?, true)?;
    let _directory = guard(dir, true)?;
    let file = dir.join(package.name(Artifact::Installer)?);
    let _image = guard(&file, false)?;
    package.verify_file(Artifact::Installer, &file, cancel)?;
    cancelled(cancel)?;
    launch(&file)
}

fn handshake_event(name: &str) -> Result<OwnedHandle> {
    let name = crate::wide(name);
    let event = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
    if event.is_null() {
        return Err(Issue::Installer);
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // CreateEvent returned a non-null owned handle, including on collision.
    let handle = unsafe { OwnedHandle::from_raw_handle(event) };
    if existing {
        return Err(Issue::Busy);
    }
    Ok(handle)
}

fn launch(file: &Path) -> Result<()> {
    let pid = process::id();
    let name = format!(r"Local\AgentMochi.Update.{pid}");
    let ready = handshake_event(&name)?;
    let accepted = handshake_event(&format!("{name}.Accepted"))?;
    let setup = Command::new(file)
        .args(["/S", &format!("/MOCHIUPDATE={pid}")])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Issue::Installer)?;
    let handles = [setup.as_raw_handle(), ready.as_raw_handle()];
    // A spawn alone does not imply setup accepted this app. Keep running
    // if Windows blocks setup, it rejects the target, or it times out.
    let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 15_000) };
    // After a timeout a late setup must not interpret an ordinary exit as consent.
    if wait != WAIT_OBJECT_0 + 1 || unsafe { SetEvent(accepted.as_raw_handle()) } == 0 {
        return Err(Issue::Installer);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_user_installations_are_eligible() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("agentmochi.exe");
        let ini = dir.path().join("AgentMochi-install.ini");
        assert!(!matches_installation(&exe, dir.path()));
        for (mode, version, ok) in [
            ("user", CURRENT, true),
            ("local", CURRENT, false),
            ("user", "0.0.1", false),
        ] {
            std::fs::write(
                &ini,
                format!(
                    "[Install]\r\nId=chukui2005.AgentMochi\r\nMode={mode}\r\nVersion={version}\r\n"
                ),
            )
            .unwrap();
            assert_eq!(matches_installation(&exe, dir.path()), ok);
            assert!(!matches_installation(
                &dir.path().join("portable.exe"),
                dir.path()
            ));
        }
    }

    #[test]
    fn checked_file_cannot_be_replaced_during_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.exe");
        std::fs::write(&path, b"example").unwrap();
        let _folder = guard(dir.path(), true).unwrap();
        let image = guard(&path, false).unwrap();
        assert!(std::fs::write(&path, b"changed").is_err());
        assert!(std::fs::rename(&path, dir.path().join("old.exe")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"example");
        drop(image);
        std::fs::write(&path, b"changed").unwrap();
    }
}
