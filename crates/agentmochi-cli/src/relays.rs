//! A private store for user-provided endpoints. Never consult a built-in key.
use agentmochi_adapters::relay::{query, valid_reading, validate};
use agentmochi_core::relay::{Kind, MAX_SITES, Problem, RELAY_MARK, Reading, Record, Site};
use agentmochi_ui::{Board, Entry, Series};
use agentmochi_windows::services::{RelayJob as Job, RelayResult as Response, Relays};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
type Result<T> = std::result::Result<T, Problem>;
const LIMIT: u64 = 1_048_576;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    data: Record,
    sealed: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    version: u8,
    next: u64,
    entries: Vec<Stored>,
}
impl Book {
    fn load(root: &Path) -> Result<Self> {
        let file = match fs::File::open(root.join("relays.json")) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    next: 1,
                    entries: vec![],
                });
            }
            _ => return Err(Problem::Storage),
        };
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Problem::Storage)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Problem::Storage);
        }
        let book: Book = serde_json::from_slice(&bytes).map_err(|_| Problem::Storage)?;
        if book.version != 1
            || book.next == 0
            || book.next > u32::MAX as u64
            || book.entries.len() > MAX_SITES
        {
            return Err(Problem::Storage);
        }
        let mut ids = std::collections::HashSet::new();
        for item in &book.entries {
            let record = &item.data;
            if record.id == 0
                || record.id >= book.next
                || !ids.insert(record.id)
                || record.sampled <= 0
                || item.sealed.is_empty()
                || item.sealed.len() > 8192
                || validate(&record.site).is_err()
                || !valid_reading(&record.site, &record.reading)
            {
                return Err(Problem::Storage);
            }
        }
        Ok(book)
    }
    fn list(self) -> Vec<Record> {
        self.entries.into_iter().map(|e| e.data).collect()
    }
    fn update(root: &Path, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<Response> {
        fs::create_dir_all(root).map_err(|_| Problem::Storage)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("relays.lock"))
            .map_err(|_| Problem::Storage)?;
        lock.try_lock().map_err(|_| Problem::Busy)?;
        let mut book = Self::load(root)?;
        edit(&mut book)?;
        let bytes = serde_json::to_vec(&book).map_err(|_| Problem::Storage)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Problem::Storage);
        }
        agentmochi_core::config::atomic_write(&root.join("relays.json"), &bytes)
            .map_err(|_| Problem::Storage)?;
        Ok(Response::List(book.list()))
    }
}

#[cfg(windows)]
fn protect(site: &Site, id: u64, key: &[u8]) -> Result<Vec<u8>> {
    let binding = serde_json::to_vec(&(id, site)).map_err(|_| Problem::Storage)?;
    agentmochi_core::credentials::seal_relay(&binding, key).map_err(|_| Problem::Storage)
}
#[cfg(windows)]
fn read_key<T>(
    site: &Site,
    id: u64,
    sealed: &[u8],
    f: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let binding = serde_json::to_vec(&(id, site)).map_err(|_| Problem::Storage)?;
    agentmochi_core::credentials::open_relay(&binding, sealed, f).map_err(|_| Problem::Storage)?
}
#[cfg(not(windows))]
fn protect(_: &Site, _: u64, _: &[u8]) -> Result<Vec<u8>> {
    Err(Problem::Storage)
}
#[cfg(not(windows))]
fn read_key<T>(_: &Site, _: u64, _: &[u8], _: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    Err(Problem::Storage)
}

struct Pending {
    site: Site,
    value: Reading,
    sealed: Vec<u8>,
    sampled: i64,
    id: u64,
}

fn handle(
    root: &Path,
    slot: &Mutex<Option<Pending>>,
    job: Job,
    fetch: &dyn Fn(&Site, &[u8]) -> Result<Reading>,
) -> Result<Response> {
    let take = || {
        slot.lock()
            .map(|mut v| v.take())
            .map_err(|_| Problem::Storage)
    };
    match job {
        Job::List => {
            take()?;
            Ok(Response::List(Book::load(root)?.list()))
        }
        Job::Preview(mut site, key) => {
            take()?;
            let book = Book::load(root)?;
            if book.entries.len() >= MAX_SITES {
                return Err(Problem::Busy);
            }
            validate(&site)?;
            let value = fetch(&site, key.as_bytes())?;
            // Bind future requests only to the particular endpoint that succeeded.
            site.kind = value.kind;
            if !valid_reading(&site, &value) {
                return Err(Problem::BadResponse);
            }
            let sealed = protect(&site, book.next, key.as_bytes())?;
            *slot.lock().map_err(|_| Problem::Storage)? = Some(Pending {
                site: site.clone(),
                value: value.clone(),
                sealed,
                sampled: crate::quota::now_unix(),
                id: book.next,
            });
            Ok(Response::Preview(site, value))
        }
        Job::Save(site, value) => {
            let preview = take()?.ok_or(Problem::Changed)?;
            if preview.site != site
                || preview.value != value
                || !(0..=600).contains(&(crate::quota::now_unix() - preview.sampled))
            {
                return Err(Problem::Changed);
            }
            Book::update(root, move |book| {
                if book.next != preview.id
                    || book.next >= u32::MAX as u64
                    || book.entries.len() >= MAX_SITES
                {
                    return Err(Problem::Changed);
                }
                let data = Record {
                    id: book.next,
                    site,
                    reading: value,
                    sampled: preview.sampled,
                };
                book.entries.push(Stored {
                    data,
                    sealed: preview.sealed,
                });
                book.next += 1;
                Ok(())
            })
        }
        Job::Refresh(row) => {
            let old = Book::load(root)?
                .entries
                .into_iter()
                .find(|e| e.data == row)
                .ok_or(Problem::Changed)?;
            let reading = read_key(&row.site, row.id, &old.sealed, |key| fetch(&row.site, key))?;
            if !valid_reading(&row.site, &reading) {
                return Err(Problem::BadResponse);
            }
            Book::update(root, move |book| {
                let stored = book
                    .entries
                    .iter_mut()
                    .find(|e| e.data == row && e.sealed == old.sealed)
                    .ok_or(Problem::Changed)?;
                stored.data.reading = reading;
                stored.data.sampled = crate::quota::now_unix();
                Ok(())
            })
        }
        Job::Remove(row) => Book::update(root, move |book| {
            let index = book
                .entries
                .iter()
                .position(|e| e.data == row)
                .ok_or(Problem::Changed)?;
            book.entries.remove(index);
            Ok(())
        }),
    }
}
pub fn service(root: PathBuf) -> Relays {
    let slot = Mutex::new(None);
    Arc::new(move |job| handle(&root, &slot, job, &query))
}

pub(crate) fn available_statistics(root: &Path) -> Result<Vec<Record>> {
    Ok(Book::load(root)?
        .list()
        .into_iter()
        .filter(|r| r.reading.kind == Kind::Sub2Api)
        .collect())
}
pub(crate) fn query_statistics(
    root: &Path,
    request: &Record,
) -> Result<agentmochi_core::usage::SiteUsage> {
    let item = Book::load(root)?
        .entries
        .into_iter()
        .find(|entry| entry.data.reading.kind == Kind::Sub2Api && entry.data == *request)
        .ok_or(Problem::Changed)?;
    read_key(&request.site, request.id, &item.sealed, |key| {
        agentmochi_adapters::relay::query_usage(&request.site, key)
    })
}
pub(crate) fn append_to(board: &mut Board, root: &Path, now: i64) {
    let Ok(book) = Book::load(root) else { return };
    for row in book.list() {
        let id = u64::MAX - row.id;
        if board.entries.iter().any(|item| item.id == id) {
            continue;
        }
        let kind = row.reading.kind;
        let value = row.reading.value.map(|v| v.normalize().to_string());
        let mut series = Series {
            key: format!("relay/{}", row.id),
            label: "Relay".into(),
            unit: row.reading.unit,
            unlimited: row.reading.unlimited,
            value,
            ..Default::default()
        };
        if let Some(v) = series.number() {
            series.points.push((row.sampled, v))
        }
        board.entries.push(Entry {
            id,
            alias: row.site.alias,
            provider: if kind == Kind::Custom {
                "Custom"
            } else {
                kind.label(true)
            },
            mark: RELAY_MARK,
            updated: Some(row.sampled),
            stale: !(0..=3600).contains(&now.saturating_sub(row.sampled)),
            series: vec![series],
            ..Default::default()
        });
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    fn site() -> Site {
        Site {
            alias: "Demo".into(),
            endpoint: "https://relay.example.org".into(),
            ..Site::default()
        }
    }
    fn fake(_: &Site, key: &[u8]) -> Result<Reading> {
        assert_eq!(key, b"only-this-site");
        Ok(Reading {
            kind: Kind::NewApi,
            value: Some(42.into()),
            unit: "quota".into(),
            unlimited: false,
        })
    }
    #[test]
    fn preview_is_ephemeral_and_failed_queries_keep_the_last_success() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let slot = Mutex::new(None);
        let run = |job| handle(root, &slot, job, &fake);
        let Response::Preview(s, v) =
            run(Job::Preview(site(), "only-this-site".to_owned().into())).unwrap()
        else {
            panic!()
        };
        assert!(!root.join("relays.json").exists());
        assert_eq!(s.kind, Kind::NewApi);
        let Response::List(rows) = run(Job::Save(s.clone(), v.clone())).unwrap() else {
            panic!()
        };
        assert_eq!(run(Job::Save(s, v)).err(), Some(Problem::Changed));
        let row = rows[0].clone();
        assert!(
            !std::fs::read_to_string(root.join("relays.json"))
                .unwrap()
                .contains("only-this-site")
        );
        let mut board = Board::default();
        append_to(&mut board, root, row.sampled);
        assert_eq!(board.entries[0].series[0].value.as_deref(), Some("42"));
        let fail = handle(root, &slot, Job::Refresh(row.clone()), &|_, _| {
            Err(Problem::Limit)
        });
        assert_eq!(fail.err(), Some(Problem::Limit));
        assert!(Book::load(root).unwrap().list() == rows);
        let Response::List(updated) = run(Job::Refresh(row)).unwrap() else {
            panic!()
        };
        let Response::List(rows) = run(Job::Remove(updated[0].clone())).unwrap() else {
            panic!()
        };
        assert!(rows.is_empty());
    }
    #[test]
    fn protected_blob_cannot_be_reused_with_another_site_or_id() {
        let mut s = site();
        let sealed = protect(&s, 11, b"only-this-site").unwrap();
        assert!(read_key(&s, 12, &sealed, |_| Ok(())).is_err());
        s.endpoint = "https://elsewhere.example.org".into();
        assert!(read_key(&s, 11, &sealed, |_| Ok(())).is_err());
        let tmp = tempfile::tempdir().unwrap();
        let slot = Mutex::new(None);
        let Response::Preview(mut s, v) = handle(
            tmp.path(),
            &slot,
            Job::Preview(site(), "only-this-site".to_string().into()),
            &fake,
        )
        .unwrap() else {
            panic!()
        };
        s.endpoint = "https://elsewhere.example.org".into();
        assert_eq!(
            handle(tmp.path(), &slot, Job::Save(s, v), &fake).err(),
            Some(Problem::Changed)
        );
        assert!(!tmp.path().join("relays.json").exists())
    }
}
