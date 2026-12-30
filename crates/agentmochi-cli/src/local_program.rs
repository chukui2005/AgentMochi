//! Local executable checks shared by discovery and authorized runtime refresh.
use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VerificationError {
    Unavailable,
    Untrusted,
}

impl From<io::Error> for VerificationError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::InvalidInput => Self::Untrusted,
            _ => Self::Unavailable,
        }
    }
}

#[cfg(windows)]
pub(crate) fn local_path(path: &Path) -> bool {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    let mut components = path.components();
    if !path.is_absolute()
        || !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || components.any(|c| c == Component::ParentDir)
    {
        return false;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let root: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    // Fixed or removable only. Ignore mapped drives and UNC paths.
    matches!(
        unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) },
        2 | 3
    )
}
#[cfg(not(windows))]
pub(crate) fn local_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
}

// Do not follow junctions to network locations or suggest Windows App
// Execution Alias placeholders instead of the native app-server binary.
fn regular(path: &Path) -> io::Result<std::fs::Metadata> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ErrorKind::InvalidInput.into());
        }
    }
    #[cfg(not(windows))]
    if meta.is_symlink() {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}

pub(crate) fn directory(dir: &Path) -> io::Result<()> {
    if !local_path(dir) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut part = PathBuf::new();
    for component in dir.components() {
        part.push(component);
        if matches!(component, std::path::Component::Normal(_)) && !regular(&part)?.is_dir() {
            return Err(ErrorKind::InvalidInput.into());
        }
    }
    Ok(())
}

pub(crate) fn regular_file(file: &Path) -> io::Result<std::fs::Metadata> {
    let meta = regular(file)?;
    if !meta.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}
