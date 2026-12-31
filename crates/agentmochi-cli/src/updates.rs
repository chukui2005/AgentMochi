//! The tray can prepare an installer. Only a settings click can launch it.
use agentmochi_adapters::update as remote;
use agentmochi_core::update::{self, Artifact, Download, Info, Issue, Job, Policy, Result};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
pub fn service(root: PathBuf) -> agentmochi_windows::services::Updates {
    Arc::new(move |job, cancel| execute(&root, job, &cancel))
}

fn directory() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("AgentMochi").join("updates"))
        .ok_or(Issue::Storage)
}

fn registered() -> bool {
    #[cfg(windows)]
    {
        agentmochi_windows::installer::registered()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Dashboard snapshots run off the UI thread. Never schedule work, create
/// preferences or consult a remote service to paint the settings badge.
pub fn ready(root: &Path) -> bool {
    let Ok(mut info) = update::load(root) else {
        return false;
    };
    if !info.newer() {
        return false;
    }
    info.managed = registered();
    inspect(root, &mut info, &AtomicBool::new(false)).is_ok() && info.offer_install()
}

fn inspect(root: &Path, info: &mut Info, cancel: &AtomicBool) -> Result<()> {
    if !info.managed || !info.newer() {
        return Ok(());
    }
    let _guard = match update::download_lock(root) {
        Err(Issue::Busy) => {
            info.preparing = true;
            return Ok(());
        }
        other => other?,
    };
    let (release, _) = update::selected(root, info.latest.as_deref().ok_or(Issue::NotFound)?)?;
    info.downloaded = release.cached_installer(&directory()?, cancel)?;
    Ok(())
}

fn download(
    root: &Path,
    version: &str,
    kind: Artifact,
    automatic: bool,
    cancel: &AtomicBool,
) -> Result<Info> {
    let _guard = update::download_lock(root)?;
    let (package, mut info) = update::selected(root, version)?;
    info.managed = registered();
    if automatic && (!info.should_prepare() || kind != Artifact::Installer) {
        return Err(Issue::Cancelled);
    }
    let dir = directory()?;
    #[cfg(windows)]
    if !automatic && kind == Artifact::Installer && info.managed && info.newer() {
        agentmochi_windows::installer::isolate_damaged(&package, &dir, cancel)?;
    }
    let path = remote::download(&package, kind, &dir, cancel)?;
    // A concurrent check may supersede this transfer. Never mark the new
    // release ready on the strength of a completed download for an older one.
    let (_, mut current) = update::selected(root, version)?;
    current.managed = registered();
    current.downloaded = Some(Download { path, kind });
    Ok(current)
}

pub fn execute(root: &Path, job: Job, cancel: &AtomicBool) -> Result<Info> {
    update::cancelled(cancel)?;
    let managed = registered();
    if managed && matches!(job, Job::View | Job::Check) {
        update::initialize_managed(root)?;
    }
    let mut info = match job {
        Job::View => update::load(root)?,
        Job::SetAutomatic(on) => update::set_automatic(root, on)?,
        Job::Check => update::check(
            root,
            Policy::Manual,
            crate::quota::now_unix(),
            cancel,
            || remote::discover(root, cancel),
        )?,
        Job::Download { version, kind } => return download(root, &version, kind, false, cancel),
        Job::Prepare { version } => {
            return download(root, &version, Artifact::Installer, true, cancel);
        }
        #[cfg(windows)]
        Job::Install { version } => {
            let _guard = update::download_lock(root)?;
            let (package, info) = update::selected(root, &version)?;
            if !info.newer() {
                return Err(Issue::Downgrade);
            }
            agentmochi_windows::installer::start(&package, &directory()?, cancel)?;
            return Ok(info);
        }
        #[cfg(not(windows))]
        Job::Install { .. } => return Err(Issue::Installer),
    };
    info.managed = managed;
    if let Err(issue) = inspect(root, &mut info, cancel) {
        update::cancelled(cancel)?;
        info.package_error = Some(issue);
    }
    Ok(info)
}

// Use the existing tray worker even when no accounts are monitored. On a
// restart a signed offer can still be pending after an interrupted transfer.
pub fn scheduled(root: &Path, startup: bool, cancel: &AtomicBool) -> Result<()> {
    update::cancelled(cancel)?;
    let managed = registered();
    if managed {
        update::initialize_managed(root)?;
    }
    let now = crate::quota::now_unix();
    let mut info = if update::automatic_due(root, now) {
        update::check(root, Policy::Scheduled, now, cancel, || {
            remote::discover(root, cancel)
        })?
    } else if startup && managed {
        update::load(root)?
    } else {
        return Ok(());
    };
    info.managed = managed;
    if info.should_prepare() {
        download(
            root,
            info.latest.as_deref().ok_or(Issue::NotFound)?,
            Artifact::Installer,
            true,
            cancel,
        )?;
    }
    Ok(())
}
