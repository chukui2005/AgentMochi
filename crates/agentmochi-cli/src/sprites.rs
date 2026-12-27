//! The settings process owns this service. Only an explicit Install job may
//! create an HTTP client. Account data and credentials are never inputs.
pub(crate) mod links;
use agentmochi_core::sprites::{
    Pack, Result, Transfer,
    store::{self, Local},
};
use agentmochi_windows::services::{SpriteJob, Sprites};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub fn service(root: PathBuf) -> Sprites {
    Arc::new(move |job, pack, progress| execute(&root, job, pack, progress))
}

fn execute(root: &Path, job: SpriteJob, pack: Pack, progress: &Transfer) -> Result<Local> {
    progress.check()?;
    let verify = job != SpriteJob::Inspect { verify: false };
    match job {
        SpriteJob::Inspect { .. } => {
            if pack == Pack::ALL[0] {
                // A live writer owns its staging files, even in another editor.
                let _ = store::cleanup(root);
            }
        }
        SpriteJob::Install => store::install(
            root,
            pack,
            progress,
            || agentmochi_adapters::update::sprite(pack, &progress.cancel),
            agentmochi_windows::hd::verify_download,
        )?,
        SpriteJob::Remove => store::remove(root, pack)?,
        SpriteJob::Dismiss => store::remember(root, pack, true)?,
        SpriteJob::Seen => store::remember(root, pack, false)?,
    }
    let mut local = store::inspect(root, pack, verify && job != SpriteJob::Install)?;
    if job == SpriteJob::Install && local.state == store::State::Unchecked {
        local.state = store::State::Installed;
    }
    #[cfg(windows)]
    if let Some(provider) = pack.info().provider {
        local.custom = agentmochi_windows::has_custom_sprite(root, provider, verify);
    }
    Ok(local)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browsing_offline_does_not_create_files_and_preferences_survive_reopen() {
        let root = tempfile::tempdir().unwrap();
        let ctl = Transfer::default();
        let make = || service(root.path().to_owned());
        for p in Pack::ALL {
            assert_eq!(
                make()(SpriteJob::Inspect { verify: true }, p, &ctl).unwrap(),
                Local::default()
            );
        }
        assert!(root.path().read_dir().unwrap().next().is_none());
        make()(SpriteJob::Seen, Pack::Claude, &ctl).unwrap();
        make()(SpriteJob::Dismiss, Pack::Kimi, &ctl).unwrap();
        assert!(
            make()(SpriteJob::Inspect { verify: false }, Pack::Claude, &ctl)
                .unwrap()
                .seen
        );
        assert!(
            make()(SpriteJob::Inspect { verify: false }, Pack::Kimi, &ctl)
                .unwrap()
                .ignored
        );
        assert_eq!(
            make()(SpriteJob::Inspect { verify: true }, Pack::Qwen, &ctl).unwrap(),
            Local::default()
        );
    }
}
