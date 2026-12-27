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
            let dir = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .ok_or(Issue::Storage)?
                .join("AgentMochi")
                .join("updates");
            let file = remote::download(&package, kind, &dir, cancel)?;
            let mut info = update::load(root)?;
            info.downloaded = Some(file);
            Ok(info)
        }
    }
}

pub fn scheduled(root: &Path, cancel: &AtomicBool) {
    let now = crate::quota::now_unix();
    let _ = update::check(root, Policy::Scheduled, now, cancel, || {
        remote::discover(cancel)
    });
}
