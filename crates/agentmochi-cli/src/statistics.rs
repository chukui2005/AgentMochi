//! Local statistics are loaded on demand in the settings process, never by the tray timer.
use agentmochi_core::{
    config::ConfigStore,
    settings::SettingsStore,
    usage::{self, Issue, Result},
};
use agentmochi_windows::services::{
    Statistics, StatisticsBook, StatisticsJob as Job, StatisticsReply as Reply,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

fn overview(root: &Path) -> Result<Reply> {
    let store = ConfigStore::new(root);
    let mut accounts = vec![];
    if store.path().try_exists().map_err(|_| Issue::Storage)? {
        let config = store.load().map_err(|_| Issue::Storage)?;
        for local in crate::summary::local_accounts(root, &config, crate::quota::now_unix()) {
            accounts.push((local.account, local.observation.state))
        }
    }
    let sources = crate::relays::available_statistics(root);
    Ok(Reply::Loaded(StatisticsBook {
        report: usage::load(root)?,
        accounts,
        sites_unavailable: sources.is_err(),
        sources: sources.unwrap_or_default(),
    }))
}
fn handle(root: &Path, job: Job) -> Result<Reply> {
    if SettingsStore::new(root).privacy() {
        return Err(Issue::Private);
    }
    match job {
        Job::Load => overview(root),
        Job::Preview(path) => usage::preview(&path).map(Reply::Preview),
        Job::Replace { old, new } => {
            usage::replace(root, old.as_ref(), new.as_ref())?;
            overview(root)
        }
        Job::Site(record) => {
            let response = crate::relays::query_statistics(root, &record).map_err(Issue::Relay)?;
            Ok(Reply::Site(record.id, response))
        }
    }
}
pub fn service(root: PathBuf) -> Statistics {
    Arc::new(move |job| handle(&root, job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::{
        model::Provider,
        relay::{Kind, Problem, Reading, Record, Site},
    };
    #[test]
    fn loading_has_no_network_or_disk_side_effect_and_privacy_blocks_pending_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let service = service(root.into());
        let Reply::Loaded(empty) = service(Job::Load).unwrap() else {
            panic!()
        };
        assert!(empty.report.is_none() && empty.sources.is_empty() && empty.accounts.is_empty());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
        let a = crate::accounts::add(
            root,
            &ConfigStore::new(root),
            Provider::Codex,
            "Example",
            true,
        )
        .unwrap();
        let Reply::Loaded(book) = service(Job::Load).unwrap() else {
            panic!()
        };
        assert_eq!(book.accounts[0].0, a);
        let record = Record {
            id: 1,
            site: Site {
                alias: "Example".into(),
                endpoint: "https://relay.example.org".into(),
                ..Site::default()
            },
            reading: Reading {
                kind: Kind::Sub2Api,
                unit: "USD".into(),
                unlimited: false,
                value: Some(10.into()),
            },
            sampled: 1,
        };
        assert_eq!(
            service(Job::Site(Box::new(record.clone()))).err(),
            Some(Issue::Relay(Problem::Changed))
        );
        SettingsStore::new(root).set_privacy(true).unwrap();
        assert_eq!(service(Job::Load).err(), Some(Issue::Private));
        assert_eq!(
            service(Job::Site(Box::new(record))).err(),
            Some(Issue::Private)
        );
        assert_eq!(
            service(Job::Preview("x.json".into())).err(),
            Some(Issue::Private)
        );
    }
}
