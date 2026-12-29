//! The tray schedules checks. Downloads always require a user request.
use agentmochi_adapters::update as remote;
use agentmochi_core::update::{self, Info, Issue, Job, Policy, Result};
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

pub fn execute(root: &Path, job: Job, cancel: &AtomicBool) -> Result<Info> {
    update::cancelled(cancel)?;
    match job {
        Job::View => update::load(root),
        Job::SetAutomatic(on) => update::set_automatic(root, on),
        Job::Check => update::check(
            root,
            Policy::Manual,
            crate::quota::now_unix(),
            cancel,
            || remote::discover(cancel),
        ),
        Job::Download { version, kind } => {
            let package = update::selected(root, &version)?;
            let dir = directory()?;
            let file = remote::download(&package, kind, &dir, cancel)?;
            let mut info = update::load(root)?;
            if info.latest.as_deref() != Some(&version) {
                return Err(Issue::Manifest);
            }
            #[cfg(windows)]
            {
                info.can_install = kind == update::Artifact::Installer
                    && info.newer()
                    && agentmochi_windows::installer::registered();
            }
            info.downloaded = Some(file);
            Ok(info)
        }
        #[cfg(windows)]
        Job::Install { version } => {
            let package = update::selected(root, &version)?;
            let info = update::load(root)?;
            if !info.newer() || info.latest.as_deref() != Some(&version) {
                return Err(Issue::Manifest);
            }
            agentmochi_windows::installer::start(&package, &directory()?, cancel)?;
            Ok(info)
        }
        #[cfg(not(windows))]
        Job::Install { .. } => Err(Issue::Installer),
    }
}

pub fn scheduled(root: &Path, cancel: &AtomicBool) {
    let now = crate::quota::now_unix();
    let _ = update::check(root, Policy::Scheduled, now, cancel, || {
        remote::discover(cancel)
    });
}
