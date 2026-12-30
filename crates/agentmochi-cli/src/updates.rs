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
            || remote::discover(root, cancel),
        ),
        Job::Download { version, kind } => {
            let (package, mut info) = update::selected(root, &version)?;
            // A concurrent check can offer a newer release during the transfer.
            // Return the file we verified. Installation rechecks the cache.
            let file = remote::download(&package, kind, &directory()?, cancel)?;
            info.downloaded = Some(update::Download {
                path: file,
                kind,
                #[cfg(windows)]
                managed: kind == update::Artifact::Installer
                    && agentmochi_windows::installer::registered(),
                #[cfg(not(windows))]
                managed: false,
            });
            Ok(info)
        }
        #[cfg(windows)]
        Job::Install { version } => {
            let (package, info) = update::selected(root, &version)?;
            if !info.newer() {
                return Err(Issue::Downgrade);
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
        remote::discover(root, cancel)
    });
}
