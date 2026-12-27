//! One managed directory per user. Manually imported skins and bundled
//! resources are outside it and are never mutation targets.
use super::{Entry, Pack, Problem, REVISION, Result, Transfer, storage};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

const DIR: &str = "sprite-packs";
const PREFIX: &str = ".amhd-v3-";
const SUFFIX: &str = ".part";

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum State {
    #[default]
    Missing,
    Unchecked,
    Installed,
    Damaged,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Local {
    pub state: State,
    pub bytes: u64,
    pub seen: bool,
    pub ignored: bool,
    pub custom: bool,
}

fn metadata(path: &Path, directory: bool) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(storage(e)),
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err(Problem::Storage);
                }
            }
            if m.is_symlink() || (directory && !m.is_dir()) || (!directory && !m.is_file()) {
                return Err(Problem::Storage);
            }
            Ok(Some(m))
        }
    }
}

fn local_root(root: &Path) -> Result<()> {
    if !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Problem::Storage);
    }
    #[cfg(windows)]
    if !matches!(root.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(Problem::Storage);
    }
    Ok(())
}

// Keep Windows from moving the directories out from under a pending write.
#[cfg(windows)]
fn pin_directory(path: &Path) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(storage)?;
    let m = file.metadata().map_err(storage)?;
    if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Problem::Storage);
    }
    Ok(file)
}

fn directory(root: &Path) -> Result<Option<PathBuf>> {
    local_root(root)?;
    if metadata(root, true)?.is_none() {
        return Ok(None);
    }
    let dir = root.join(DIR);
    Ok(metadata(&dir, true)?.map(|_| dir))
}

struct Writer {
    dir: PathBuf,
    _lock: File,
    #[cfg(windows)]
    _dirs: [File; 2],
}
impl Writer {
    fn acquire(root: &Path) -> Result<Self> {
        local_root(root)?;
        if metadata(root, true)?.is_none() {
            fs::create_dir_all(root).map_err(storage)?;
        }
        #[cfg(windows)]
        let parent = pin_directory(root)?;
        let dir = root.join(DIR);
        if metadata(&dir, true)?.is_none() {
            fs::create_dir_all(&dir).map_err(storage)?;
        }
        #[cfg(windows)]
        let child = pin_directory(&dir)?;
        let path = dir.join(".install.lock");
        metadata(&path, false)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(storage)?;
        lock.try_lock().map_err(|_| Problem::Busy)?;
        Ok(Self {
            dir,
            _lock: lock,
            #[cfg(windows)]
            _dirs: [parent, child],
        })
    }
    fn clean(&self) -> Result<()> {
        for item in fs::read_dir(&self.dir).map_err(storage)? {
            let item = item.map_err(storage)?;
            let name = item.file_name();
            let Some(key) = name
                .to_str()
                .and_then(|n| n.strip_prefix(PREFIX))
                .and_then(|n| n.strip_suffix(SUFFIX))
            else {
                continue;
            };
            if key.len() == 16
                && key.bytes().all(|b| b.is_ascii_alphanumeric())
                && matches!(metadata(&item.path(), false), Ok(Some(_)))
            {
                let _ = fs::remove_file(item.path());
            }
        }
        Ok(())
    }
}

/// Do not create storage when the settings window is simply opened.
pub fn cleanup(root: &Path) -> Result<()> {
    if directory(root)?.is_some() {
        Writer::acquire(root)?.clean()?;
    }
    Ok(())
}

fn flag_path(dir: &Path, p: Pack) -> PathBuf {
    dir.join(format!("{}-{}.prompt", p.info().id, REVISION))
}
fn flag(dir: &Path, p: Pack) -> Result<u8> {
    let path = flag_path(dir, p);
    let Some(m) = metadata(&path, false)? else {
        return Ok(0);
    };
    if m.len() != 1 {
        return Err(Problem::Storage);
    }
    let mut buf = [0; 1];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(storage)?;
    match buf[0] {
        1 | 2 => Ok(buf[0]),
        _ => Err(Problem::Storage),
    }
}

fn set_flag(dir: &Path, p: Pack, value: u8) -> Result<()> {
    let path = flag_path(dir, p);
    metadata(&path, false)?;
    crate::config::atomic_write(&path, &[value]).map_err(storage)
}

/// One byte per revision and pack. A late "seen" can never undo "ignore".
pub fn remember(root: &Path, p: Pack, ignore: bool) -> Result<()> {
    let writer = Writer::acquire(root)?;
    let value = if ignore { 2 } else { 1 };
    if flag(&writer.dir, p)? < value {
        set_flag(&writer.dir, p, value)?;
    }
    Ok(())
}

fn matches_file(path: &Path, info: &Entry, progress: &Transfer) -> Result<bool> {
    let Some(m) = metadata(path, false)? else {
        return Ok(false);
    };
    if m.len() != info.bytes {
        return Ok(false);
    }
    let file = File::open(path).map_err(storage)?;
    match info.copy_verified(file, io::sink(), progress) {
        Ok(()) => Ok(true),
        Err(Problem::Invalid) => Ok(false),
        Err(Problem::Network) => Err(Problem::Storage),
        Err(e) => Err(e),
    }
}

pub fn inspect(root: &Path, p: Pack, verify: bool) -> Result<Local> {
    let Some(dir) = directory(root)? else {
        return Ok(Local::default());
    };
    let path = dir.join(p.filename());
    let flags = flag(&dir, p)?;
    let mut local = Local {
        seen: flags != 0,
        ignored: flags == 2,
        ..Local::default()
    };
    if let Some(m) = metadata(&path, false)? {
        local.bytes = m.len();
        local.state = if m.len() != p.info().bytes {
            State::Damaged
        } else if !verify {
            State::Unchecked
        } else if matches_file(&path, p.info(), &Transfer::default())? {
            State::Installed
        } else {
            State::Damaged
        };
    }
    Ok(local)
}

// Validate the exact handle passed to the decoder. The file may have changed
// independently of the settings process since the last successful installation.
pub fn playback(root: &Path, p: Pack) -> Option<File> {
    let path = directory(root).ok()??.join(p.filename());
    if metadata(&path, false).ok()??.len() != p.info().bytes {
        return None;
    }
    let mut file = File::open(&path).ok()?;
    p.info()
        .copy_verified(&mut file, io::sink(), &Transfer::default())
        .ok()?;
    Some(file)
}

fn ensure_space(_dir: &Path, required: u64) -> Result<()> {
    #[cfg(windows)]
    {
        use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
        let mut bytes = 0;
        let wide: Vec<_> = _dir.as_os_str().encode_wide().chain([0]).collect();
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut bytes,
                null_mut(),
                null_mut(),
            )
        };
        if ok != 0 && bytes < required {
            return Err(Problem::Space(required - bytes));
        }
    }
    #[cfg(not(windows))]
    let _ = required;
    Ok(())
}

pub fn install<R: Read>(
    root: &Path,
    p: Pack,
    progress: &Transfer,
    fetch: impl FnOnce() -> Result<R>,
    validate: impl FnOnce(File, &Transfer) -> Result<()>,
) -> Result<()> {
    stage(root, p, p.info(), progress, fetch, validate)
}

fn stage<R: Read>(
    root: &Path,
    p: Pack,
    info: &Entry,
    progress: &Transfer,
    fetch: impl FnOnce() -> Result<R>,
    validate: impl FnOnce(File, &Transfer) -> Result<()>,
) -> Result<()> {
    progress.check()?;
    let writer = Writer::acquire(root)?;
    let dir = &writer.dir;
    writer.clean()?;
    let path = dir.join(p.filename());
    if matches_file(&path, info, progress)? {
        return Ok(());
    }
    progress
        .received
        .store(0, std::sync::atomic::Ordering::Relaxed);
    ensure_space(dir, info.bytes)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(PREFIX)
        .suffix(SUFFIX)
        .rand_bytes(16)
        .tempfile_in(dir)
        .map_err(storage)?;
    progress.check()?;
    let input = fetch()?;
    info.copy_verified(input, &mut tmp, progress)?;
    progress.check()?;
    validate(tmp.as_file().try_clone().map_err(storage)?, progress)?;
    tmp.as_file().sync_all().map_err(storage)?;
    metadata(&path, false)?;
    progress.check()?;
    tmp.persist(path).map_err(|e| storage(e.error))?;
    Ok(())
}

pub fn remove(root: &Path, p: Pack) -> Result<()> {
    let writer = Writer::acquire(root)?;
    let dir = &writer.dir;
    let target = dir.join(p.filename());
    let exists = metadata(&target, false)?.is_some();
    let previous = flag(dir, p)?;
    set_flag(dir, p, 2)?;
    if exists && let Err(err) = fs::remove_file(target) {
        if previous == 0 {
            let _ = fs::remove_file(flag_path(dir, p));
        } else {
            let _ = set_flag(dir, p, previous);
        }
        return Err(storage(err));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
