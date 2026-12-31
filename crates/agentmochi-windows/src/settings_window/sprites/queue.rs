//! One finite worker per batch. No polling thread, persisted queue or automatic retry.
use crate::services::{SpriteJob as Job, Sprites};
use agentmochi_core::model::Provider;
use agentmochi_core::sprites::{
    Pack, Problem, Result, Transfer,
    store::{Local, State},
};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, Receiver, TryRecvError},
    },
};

type Item = (Pack, Arc<Transfer>);
struct Active {
    job: Job,
    items: Vec<Item>,
    index: usize,
    rx: Receiver<Result<Local>>,
}

#[derive(Default)]
pub(super) struct Queue {
    pub service: Option<Sprites>,
    pub local: [Local; 8],
    pub errors: [Option<(Job, Problem)>; 8],
    pub ready: bool,
    active: Option<Active>,
    writing: Option<(Provider, std::thread::JoinHandle<bool>)>,
    pub local_outcome: Option<(Provider, bool)>,
    verify_later: bool,
    pub last_install: Option<InstallCounts>,
}

/// The current batch only. No account names, service identifiers or persisted history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct InstallCounts {
    pub installed: usize,
    pub failed: usize,
    pub cancelled: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Progress {
    pub pack: Pack,
    pub current: usize,
    pub total: usize,
    pub bytes: u64,
    pub stopping: bool,
}

impl Queue {
    pub fn busy(&self) -> bool {
        self.active.is_some() || self.writing()
    }
    pub fn writing(&self) -> bool {
        self.writing.is_some()
    }
    pub fn write_local(&mut self, provider: Provider, job: impl FnOnce() -> bool + Send + 'static) {
        if self.busy() {
            return;
        }
        self.local_outcome = None;
        self.last_install = None;
        match std::thread::Builder::new()
            .name("skin-local".into())
            .spawn(job)
        {
            Ok(handle) => self.writing = Some((provider, handle)),
            Err(_) => self.local_outcome = Some((provider, false)),
        }
    }
    fn finish_local(&mut self) {
        if let Some((provider, worker)) = self.writing.take() {
            self.local_outcome = Some((provider, worker.join().unwrap_or(false)));
        }
    }
    pub fn progress(&self) -> Option<Progress> {
        let active = self.active.as_ref().filter(|a| a.job == Job::Install)?;
        let (pack, ctl) = &active.items[active.index];
        Some(Progress {
            pack: *pack,
            current: active.index + 1,
            total: active.items.len(),
            bytes: ctl.received.load(Ordering::Acquire),
            stopping: ctl.cancel.load(Ordering::Acquire),
        })
    }
    pub fn queued(&self, pack: Pack) -> bool {
        self.active.as_ref().is_some_and(|a| {
            a.job == Job::Install && a.items[a.index..].iter().any(|i| i.0 == pack)
        })
    }
    pub fn cancel(&self) {
        if let Some(a) = &self.active {
            for (_, ctl) in &a.items {
                ctl.cancel.store(true, Ordering::Release);
            }
        }
    }
    pub fn finish(&mut self) {
        self.cancel();
        self.verify_later = false;
        self.finish_local();
        if let Some(a) = self.active.take() {
            // Allow the writer to release its file and remove any pending temp.
            for _ in a.rx {}
        }
    }
    pub fn scan(&mut self, verify: bool) {
        if self.busy() {
            self.verify_later |= verify;
            return;
        }
        self.submit(Job::Inspect { verify }, Pack::ALL);
    }
    pub fn installable(&self, p: Pack) -> bool {
        self.ready
            && matches!(
                self.local[p as usize].state,
                State::Missing | State::Damaged
            )
            && !matches!(self.errors[p as usize], Some((Job::Inspect { .. }, _)))
    }
    pub fn failed(&self) -> Vec<Pack> {
        Pack::ALL
            .into_iter()
            .filter(|&p| {
                matches!(self.errors[p as usize], Some((Job::Install, _))) && self.installable(p)
            })
            .collect()
    }
    pub fn submit(&mut self, job: Job, packs: impl IntoIterator<Item = Pack>) -> bool {
        if self.busy() {
            return false;
        }
        let Some(service) = self.service.clone() else {
            return false;
        };
        let unique: BTreeSet<_> = packs
            .into_iter()
            .filter(|&p| job != Job::Install || self.installable(p))
            .collect();
        if unique.is_empty() {
            return false;
        }
        if matches!(job, Job::Install | Job::Remove) {
            self.last_install = None;
            self.local_outcome = None;
        }
        let items: Vec<_> = unique
            .into_iter()
            .map(|p| (p, Arc::new(Transfer::default())))
            .collect();
        let work = items.clone();
        let (tx, rx) = mpsc::sync_channel(items.len());
        if std::thread::Builder::new()
            .name("sprite-pack".to_owned())
            .spawn(move || {
                for (p, ctl) in work {
                    let result = ctl.check().and_then(|_| service(job, p, &ctl));
                    if tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .is_err()
        {
            if job == Job::Install {
                self.last_install = Some(InstallCounts {
                    failed: items.len(),
                    ..Default::default()
                });
            }
            for (p, _) in items {
                self.errors[p as usize] = Some((job, Problem::Storage));
            }
            return false;
        }
        self.active = Some(Active {
            job,
            items,
            index: 0,
            rx,
        });
        true
    }

    pub fn poll(&mut self) {
        if self
            .writing
            .as_ref()
            .is_some_and(|(_, task)| task.is_finished())
        {
            self.finish_local();
            if std::mem::take(&mut self.verify_later) {
                self.scan(true);
            } else if let Some((provider, true)) = self.local_outcome
                && let Some(pack) = Pack::for_provider(provider)
            {
                self.submit(Job::Inspect { verify: true }, [pack]);
            }
        }
        while let Some(a) = &mut self.active {
            let response = match a.rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(Problem::Storage),
            };
            let i = a.items[a.index].0 as usize;
            if a.job == Job::Install {
                let counts = self.last_install.get_or_insert_default();
                match response {
                    Ok(_) => counts.installed += 1,
                    Err(Problem::Cancelled) => counts.cancelled += 1,
                    Err(_) => counts.failed += 1,
                }
            }
            match response {
                Ok(local) => {
                    self.local[i] = local;
                    let keep = matches!(a.job, Job::Inspect { .. })
                        && matches!(self.errors[i], Some((Job::Install, _)))
                        && local.state != State::Installed;
                    if !keep {
                        self.errors[i] = None;
                    }
                }
                Err(Problem::Cancelled) => {}
                Err(err) => self.errors[i] = Some((a.job, err)),
            }
            a.index += 1;
            if a.index == a.items.len() {
                if matches!(a.job, Job::Inspect { .. }) {
                    self.ready = true;
                }
                self.active = None;
                if std::mem::take(&mut self.verify_later) {
                    self.scan(true);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    fn done(q: &mut Queue) {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while q.busy() {
            q.poll();
            assert!(std::time::Instant::now() < limit);
            std::thread::yield_now();
        }
    }
    fn installed() -> Result<Local> {
        Ok(Local {
            state: State::Installed,
            ..Default::default()
        })
    }
    #[test]
    fn local_writes_do_not_overlap_and_finish_without_another_window() {
        let mut q = Queue::default();
        let (tx, rx) = std::sync::mpsc::channel();
        q.write_local(Provider::Deepseek, move || rx.recv().is_ok());
        assert!(q.busy());
        q.write_local(Provider::Codex, || false);
        assert!(!q.submit(Job::Install, [Pack::ALL[0]]));
        tx.send(()).unwrap();
        done(&mut q);
        assert_eq!(q.local_outcome, Some((Provider::Deepseek, true)));
        q.write_local(Provider::ClaudeCode, || false);
        assert!(q.local_outcome.is_none());
        q.finish();
        assert!(!q.busy());
        assert_eq!(q.local_outcome, Some((Provider::ClaudeCode, false)));
    }
    #[test]
    fn local_changes_verify_only_the_affected_pack_unless_a_full_check_is_pending() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let record = calls.clone();
        let mut q = Queue {
            ready: true,
            service: Some(Arc::new(move |job, pack, _| {
                assert_eq!(job, Job::Inspect { verify: true });
                record.lock().unwrap().push(pack);
                installed()
            })),
            ..Default::default()
        };
        q.write_local(Provider::Deepseek, || true);
        done(&mut q);
        assert_eq!(*calls.lock().unwrap(), [Pack::DeepSeek]);
        calls.lock().unwrap().clear();
        q.write_local(Provider::ClaudeCode, || false);
        done(&mut q);
        q.write_local(Provider::Siliconflow, || true);
        done(&mut q);
        assert!(calls.lock().unwrap().is_empty());
        q.write_local(Provider::Deepseek, || true);
        q.scan(true);
        done(&mut q);
        assert_eq!(*calls.lock().unwrap(), Pack::ALL);
    }

    #[test]
    fn only_failed_pack_retried_and_duplicate_click_ignored() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let copy = calls.clone();
        let mut q = Queue {
            ready: true,
            service: Some(Arc::new(move |job, p, _| {
                assert_eq!(job, Job::Install);
                let mut log = copy.lock().unwrap();
                log.push(p);
                if log.len() == 2 {
                    return Err(Problem::Network);
                }
                installed()
            })),
            ..Default::default()
        };
        let batch = [Pack::Claude, Pack::DeepSeek, Pack::Gemini];
        assert!(q.submit(Job::Install, batch.into_iter().chain(batch)));
        assert!(!q.submit(Job::Install, batch));
        done(&mut q);
        assert_eq!(q.failed(), vec![Pack::DeepSeek]);
        assert_eq!(
            q.last_install,
            Some(InstallCounts {
                installed: 2,
                failed: 1,
                cancelled: 0
            })
        );
        assert_eq!(calls.lock().unwrap().as_slice(), batch);
        assert!(q.submit(Job::Install, q.failed()));
        done(&mut q);
        assert!(q.failed().is_empty());
        assert_eq!(
            q.last_install,
            Some(InstallCounts {
                installed: 1,
                failed: 0,
                cancelled: 0
            })
        );
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            [Pack::Claude, Pack::DeepSeek, Pack::Gemini, Pack::DeepSeek]
        );
        assert!(!q.submit(Job::Install, batch));
    }
    #[test]
    fn cancel_second_item_keeps_first_and_never_requests_last() {
        let (tx, rx) = mpsc::channel();
        let timeout = std::time::Duration::from_secs(5);
        let mut q = Queue {
            ready: true,
            service: Some(Arc::new(move |_, p, t| {
                let (resume, paused) = mpsc::channel();
                if p == Pack::Grok {
                    t.received.store(4096, Ordering::Release);
                }
                tx.send((p, resume)).unwrap();
                paused.recv_timeout(timeout).unwrap();
                t.check()?;
                installed()
            })),
            ..Default::default()
        };
        assert!(q.submit(Job::Install, [Pack::Claude, Pack::Grok, Pack::Gemini]));
        let (pack, first) = rx.recv_timeout(timeout).unwrap();
        assert_eq!(pack, Pack::Claude);
        assert_eq!(q.progress().unwrap().bytes, 0);
        first.send(()).unwrap();
        let (pack, second) = rx.recv_timeout(timeout).unwrap();
        assert_eq!(pack, Pack::Grok);
        q.poll();
        assert_eq!(q.progress().unwrap().bytes, 4096);
        assert_eq!(q.progress().unwrap().current, 2);
        assert!(q.queued(Pack::Gemini));
        q.cancel();
        second.send(()).unwrap();
        done(&mut q);
        assert_eq!(
            q.last_install,
            Some(InstallCounts {
                installed: 1,
                failed: 0,
                cancelled: 2
            })
        );
        assert_eq!(q.local[Pack::Claude as usize].state, State::Installed);
        assert_eq!(q.local[Pack::Gemini as usize].state, State::Missing);
        assert!(rx.try_recv().is_err());
    }
}
