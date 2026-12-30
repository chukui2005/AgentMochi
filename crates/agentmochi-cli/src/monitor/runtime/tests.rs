use super::*;
use crate::report::{CliMetric, SafeMetric};
use crate::runtime_reading::{LoginCheck, failed};
use agentmochi_adapters::{CopilotMetricKind, CopilotQuotaLimit, CreditsState};
use agentmochi_windows::connections::Job;
use std::cell::Cell;

mod oauth;

// Encode the pre-OAuth shape independently of the current grant writer.
fn seal_legacy(auth: &Authorization, binding: &Binding) -> Vec<u8> {
    agentmochi_core::credentials::seal_runtime(
        &serde_json::to_vec(auth).unwrap(),
        &serde_json::to_vec(binding).unwrap(),
    )
    .unwrap()
}

fn approved_path(root: &Path, auth: &Authorization) -> Option<String> {
    match inspect_grant(root, auth).0?.source {
        RuntimeSource::Program(path) => Some(path),
        RuntimeSource::CodexOAuth => None,
    }
}

fn program_binding(root: &Path, auth: &Authorization) -> Binding {
    let Grant::Program(binding) = load(root, auth).unwrap() else {
        panic!("expected a program grant");
    };
    binding
}

fn reading(p: Provider, at: i64, used: i32) -> Reading {
    let metric = match p {
        Provider::Codex => SafeMetric::Cli(CliMetric::Quota {
            limit_id: "codex".into(),
            duration_minutes: Some(300),
            reset_at_unix: Some(99999),
            used_percent: Some(used.into()),
            remaining_percent: Some((100 - used).into()),
            expired: None,
        }),
        Provider::GithubCopilot => SafeMetric::Copilot(CopilotQuotaLimit {
            kind: CopilotMetricKind::CopilotQuota,
            quota_type: "premium_interactions".into(),
            entitlement_requests: Some(100),
            used_requests: Some(used.into()),
            remaining_percentage: Some((100 - used).into()),
            reset_at_unix: Some(99999),
            unlimited: false,
        }),
        _ => unreachable!(),
    };
    (
        QueryResult {
            status: "ok".into(),
            stale: false,
            last_success_unix: Some(at),
            metrics: vec![metric],
        },
        Some([7; 32]),
    )
}

fn fixture(p: Provider, test: impl FnOnce(&Request<'_>, &str, &Cell<i64>)) {
    let temp = tempfile::tempdir().unwrap();
    // The runner's TEMP can contain an 8.3 alias. Model the registered package
    // under its long path, then introduce short names only in the alias tests.
    let expanded = expand_short_path(temp.path().to_str().unwrap());
    let root = expanded.as_deref().unwrap_or_else(|| temp.path());
    let store = ConfigStore::new(root);
    let account = crate::accounts::add(root, &store, p, "Demo", true).unwrap();
    crate::accounts::add(root, &store, p, "Other", true).unwrap();
    let config = store.load().unwrap();
    let exe = root.join(if p == Provider::Codex {
        "codex.exe"
    } else {
        "copilot-runtime.exe"
    });
    fs::write(&exe, b"fake local runtime").unwrap();
    let clock = Cell::new(1000);
    test(
        &Request {
            root,
            store: &store,
            config: &config,
            account: &account,
            now: &|| clock.get(),
            oauth: codex_oauth::Reader {
                home: &|| panic!("unexpected OAuth read"),
                transport: &LazyHttp::default(),
            },
        },
        exe.to_str().unwrap(),
        &clock,
    );
}

fn grant(r: &Request<'_>, path: &str) -> Authorization {
    r.enroll(path, |exe, _, pin| {
        assert_eq!(exe, Path::new(path));
        assert!(pin.is_none());
        reading(r.account.provider, (r.now)(), 10)
    })
    .unwrap();
    coordination::load_authorizations(r.root).pop().unwrap()
}

fn packaged_codex(root: &Path, version: &str) -> PathBuf {
    let path = root
        .join("WindowsApps")
        .join(format!("OpenAI.Codex_{version}_x64__2p2nqsd0c76g0"))
        .join(r"app\resources\codex.exe");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, version).unwrap();
    path
}

fn package_root(exe: &Path) -> Result<PathBuf, VerificationError> {
    Ok(exe.ancestors().nth(3).unwrap().to_owned())
}

fn prepare_codex_upgrade(r: &Request<'_>) -> (Authorization, PathBuf, PathBuf) {
    let old = packaged_codex(r.root, "1.0.0.0");
    let auth = grant(r, old.to_str().unwrap());
    let next = packaged_codex(r.root, "2.0.0.0");
    (auth, old, next)
}

#[test]
fn codex_desktop_upgrade_keeps_the_login_and_schedule() {
    fixture(Provider::Codex, |r, _, clock| {
        let old = packaged_codex(r.root, "1.9.0.0");
        let auth = grant(r, old.to_str().unwrap());
        let row = crate::connections::inspect(r.root, r.store)
            .unwrap()
            .entries
            .remove(0);
        let seen = row.runtime.unwrap();
        assert!(matches!(seen.source, RuntimeSource::Program(ref path) if Path::new(path) == old));
        fs::remove_file(old).unwrap();
        // The second upgrade deliberately leaves the previous file in place.
        for version in ["1.10.0.0", "2.0.0.0"] {
            let next = packaged_codex(r.root, version);
            let store = ConfigStore::new(r.root);
            let config = store.load().unwrap();
            let restarted = Request {
                store: &store,
                config: &config,
                ..*r
            };
            let due = clock.get() + i64::from(config.refresh_seconds);
            clock.set(due);
            let result = restarted
                .refresh_with_registry(
                    auth.generation,
                    false,
                    || package_root(&next),
                    |exe, _, identity| {
                        assert_eq!(exe, next);
                        assert_eq!(identity, Some([7; 32]));
                        reading(Provider::Codex, clock.get(), 20)
                    },
                )
                .unwrap();
            assert_eq!(result.status, "ok");
            assert_eq!(approved_path(r.root, &auth).as_deref(), next.to_str());
            let binding = program_binding(r.root, &auth);
            assert_eq!(
                binding.executable,
                inspect_executable(Provider::Codex, &binding.path)
                    .unwrap()
                    .digest
            );
            assert!(due_accounts_now(r.root, &|| due).is_empty());
            let manual = restarted
                .refresh_with_registry(
                    seen.generation,
                    true,
                    || package_root(&next),
                    |exe, _, _| {
                        assert_eq!(exe, next);
                        reading(Provider::Codex, clock.get(), 30)
                    },
                )
                .unwrap();
            assert_eq!(manual.status, "ok");
        }
        let latest = PathBuf::from(approved_path(r.root, &auth).unwrap());
        fs::write(&latest, b"same name, different file").unwrap();
        let denied = r
            .refresh_with_registry(
                auth.generation,
                true,
                || package_root(&latest),
                |_, _, _| unreachable!(),
            )
            .unwrap();
        assert_eq!(denied.status, "needs_auth");
    });
}

#[test]
fn codex_registration_gap_and_locked_update_retry_without_pausing() {
    use std::os::windows::fs::OpenOptionsExt;
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, old, next) = prepare_codex_upgrade(r);
        fs::remove_file(&old).unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(0)
            .open(&next)
            .unwrap();
        let generation = auth.generation;
        let interval = i64::from(r.config.refresh_seconds);
        for registration in [Err(VerificationError::Unavailable), package_root(&next)] {
            clock.set(clock.get() + interval);
            let state = r
                .refresh_with_registry(generation, false, || registration, |_, _, _| unreachable!())
                .unwrap();
            assert_eq!(state.status, "waiting");
            assert_eq!(state.last_success_unix, Some(1000));
            assert_eq!(approved_path(r.root, &auth).as_deref(), old.to_str());
            let schedule =
                coordination::load_schedule(r.root, auth.provider, auth.account_id).unwrap();
            assert_eq!(schedule.failures, 0);
            assert_eq!(schedule.next_attempt_unix, Some(clock.get() + interval));
        }
        drop(lock);
        clock.set(clock.get() + interval);
        let state = r
            .refresh_with_registry(
                generation,
                false,
                || package_root(&next),
                |_, _, _| reading(Provider::Codex, clock.get(), 40),
            )
            .unwrap();
        assert_eq!(state.status, "ok");
    });
}

#[test]
fn incomplete_store_upgrade_retries_but_same_version_replacement_pauses() {
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, old, next) = prepare_codex_upgrade(r);
        fs::remove_file(&old).unwrap();
        let interval = i64::from(r.config.refresh_seconds);
        for (file, expected) in [
            (None, "waiting"),
            (Some(""), "waiting"),
            (Some("installed"), "ok"),
            (Some(""), "needs_auth"),
        ] {
            match file {
                None => fs::remove_file(&next).unwrap(),
                Some(bytes) => fs::write(&next, bytes).unwrap(),
            }
            clock.set(clock.get() + interval);
            let result = r
                .refresh_with_registry(
                    auth.generation,
                    false,
                    || package_root(&next),
                    |_, _, _| {
                        assert_eq!(expected, "ok");
                        reading(Provider::Codex, clock.get(), 60)
                    },
                )
                .unwrap();
            assert_eq!(result.status, expected);
            if expected == "waiting" {
                assert_eq!(result.last_success_unix, Some(1000));
                assert_eq!(approved_path(r.root, &auth).as_deref(), old.to_str());
            }
        }
        assert!(approved_path(r.root, &auth).is_none());
    });
}

#[test]
fn settings_rollback_precedes_package_selection_and_query() {
    use std::{sync::mpsc, thread, time::Duration};
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, old, next) = prepare_codex_upgrade(r);
        let writer = r.store.writer().unwrap();
        writer.update(|c| c.refresh_seconds = 300).unwrap();
        let transient = r.store.load().unwrap();
        let (started, start) = mpsc::channel();
        let (selected, selection) = mpsc::channel();
        let request = Request {
            config: &transient,
            now: &|| {
                let _ = started.send(());
                clock.get()
            },
            ..*r
        };
        clock.set(2000);
        let original = r.config.refresh_seconds;
        let result = thread::scope(|scope| {
            let rollback = scope.spawn(move || {
                start.recv_timeout(Duration::from_secs(10)).unwrap();
                let premature = selection.recv_timeout(Duration::from_millis(250)).is_ok();
                writer.update(|c| c.refresh_seconds = original).unwrap();
                premature
            });
            let result = request.refresh_with_registry(
                auth.generation,
                false,
                || {
                    selected.send(()).unwrap();
                    package_root(&next)
                },
                |_, _, _| panic!("query ran with temporary settings"),
            );
            assert!(
                !rollback.join().unwrap(),
                "package chosen before settings settled"
            );
            result
        });
        assert_eq!(result, Err(State::Changed));
        assert_eq!(approved_path(r.root, &auth).as_deref(), old.to_str());
    });
}

#[test]
fn account_change_at_commit_discards_the_upgrade_and_success() {
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, _, next) = prepare_codex_upgrade(r);
        let file = binding_path(r.root, auth.account_id);
        let binding = fs::read(&file).unwrap();
        let snapshot = || cache::read_snapshot(r.root, auth.provider, auth.account_id).unwrap();
        let previous = snapshot();
        let after_read = Cell::new(false);
        let request = Request {
            now: &|| {
                if after_read.replace(false) {
                    crate::accounts::rename(r.store, auth.account_id, "Renamed").unwrap();
                }
                clock.get()
            },
            ..*r
        };
        clock.set(2000);
        let result = request.refresh_with_registry(
            auth.generation,
            false,
            || package_root(&next),
            |exe, _, _| {
                assert_eq!(exe, next);
                after_read.set(true);
                reading(Provider::Codex, clock.get(), 50)
            },
        );
        assert_eq!(result, Err(State::Changed));
        assert_eq!(snapshot(), previous);
        let schedule = coordination::load_schedule(r.root, auth.provider, auth.account_id).unwrap();
        assert_eq!(schedule.last_success_unix, Some(1000));
        assert!(fs::read(&file).unwrap() == binding);
    });
}

#[test]
fn locked_binding_does_not_publish_a_success_before_the_upgrade_is_durable() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, old, next) = prepare_codex_upgrade(r);
        let file = binding_path(r.root, auth.account_id);
        let original = fs::read(&file).unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&file)
            .unwrap();
        let snapshot = || cache::read_snapshot(r.root, auth.provider, auth.account_id).unwrap();
        let previous = snapshot();
        let interval = i64::from(r.config.refresh_seconds);
        let refresh = || {
            r.refresh_with_registry(
                auth.generation,
                false,
                || package_root(&next),
                |exe, _, _| {
                    assert_eq!(exe, next);
                    reading(Provider::Codex, clock.get(), 50)
                },
            )
        };
        clock.set(2000);
        let result = refresh();
        let schedule = coordination::load_schedule(r.root, auth.provider, auth.account_id).unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(snapshot(), previous);
        assert_eq!(schedule.last_success_unix, Some(1000));
        assert_eq!(schedule.next_attempt_unix, Some(2000 + interval));
        assert_eq!(result.unwrap().status, "waiting");
        drop(lock);
        clock.set(2000 + interval);
        assert_eq!(refresh().unwrap().status, "ok");
        assert_eq!(approved_path(r.root, &auth).as_deref(), next.to_str());
        assert_eq!(snapshot().last_success_unix, Some(clock.get()));
        clock.set(clock.get() + interval);
        let downgrade = r
            .refresh_with_registry(
                auth.generation,
                false,
                || package_root(&old),
                |_, _, _| unreachable!(),
            )
            .unwrap();
        assert_eq!(downgrade.status, "needs_auth");
    });
}

#[test]
fn untrusted_package_registration_pauses_without_trying_the_old_program() {
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, _, _) = prepare_codex_upgrade(r);
        clock.set(2000);
        let result = r
            .refresh_with_registry(
                auth.generation,
                false,
                || Err(VerificationError::Untrusted),
                |_, _, _| unreachable!(),
            )
            .unwrap();
        assert_eq!(result.status, "needs_auth");
        assert_eq!(result.last_success_unix, Some(1000));
        assert!(approved_path(r.root, &auth).is_none());
    });
}

#[test]
fn codex_upgrade_never_commits_after_a_failed_read_or_login_change() {
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, _, next) = prepare_codex_upgrade(r);
        let file = binding_path(r.root, auth.account_id);
        let original = fs::read(&file).unwrap();
        let generation = auth.generation;
        clock.set(2000);
        for status in ["timeout", "rate_limited"] {
            let result = r
                .refresh_with_registry(
                    generation,
                    true,
                    || package_root(&next),
                    |_, _, _| failed(status),
                )
                .unwrap();
            assert_eq!(result.status, status);
            assert_eq!(result.last_success_unix, Some(1000));
            assert_eq!(fs::read(&file).unwrap(), original);
        }
        assert_eq!(
            r.refresh_with_registry(
                generation,
                true,
                || unreachable!(),
                |_, _, _| unreachable!()
            ),
            Err(State::Limited)
        );
        clock.set(5000);
        let changed = r
            .refresh_with_registry(
                generation,
                false,
                || package_root(&next),
                |_, _, _| (reading(Provider::Codex, clock.get(), 99).0, Some([8; 32])),
            )
            .unwrap();
        assert_eq!(changed.status, "needs_auth");
        assert_eq!(
            changed.metrics,
            reading(Provider::Codex, 1000, 10).0.metrics
        );
        assert_eq!(fs::read(&file).unwrap(), original);
        assert!(approved_path(r.root, &auth).is_none());
        assert!(due_accounts_now(r.root, &|| 50000).is_empty());
    });
}

#[test]
fn codex_renewal_does_not_restore_a_revoked_grant() {
    fixture(Provider::Codex, |r, _, clock| {
        let (auth, _, next) = prepare_codex_upgrade(r);
        clock.set(2000);
        let result = r.refresh_with_registry(
            auth.generation,
            false,
            || package_root(&next),
            |_, _, _| {
                disable(r.root, r.store, auth.account_id).unwrap();
                reading(Provider::Codex, clock.get(), 90)
            },
        );
        assert_eq!(result, Err(State::Changed));
        assert!(coordination::load_authorizations(r.root).is_empty());
        assert!(!binding_path(r.root, auth.account_id).exists());
        assert!(cache::read_snapshot(r.root, auth.provider, auth.account_id).is_none());
    });
}

#[test]
fn grants_survive_restart_and_refresh_only_when_due() {
    for p in [Provider::Codex, Provider::GithubCopilot] {
        fixture(p, |r, path, clock| {
            let auth = grant(r, path);
            let (root, id, g) = (r.root, r.account.id, auth.generation);
            let sealed = fs::read(binding_path(root, id)).unwrap();
            assert!(!sealed.windows(path.len()).any(|w| w == path.as_bytes()));
            assert!(!sealed.windows(32).any(|w| w == [7; 32]));
            assert_eq!(approved_path(root, &auth).as_deref(), Some(path));
            assert!(
                load(
                    root,
                    &Authorization {
                        generation: g + 1,
                        ..auth.clone()
                    }
                )
                .is_none()
            );
            assert!(
                load(
                    root,
                    &Authorization {
                        account_id: id + 1,
                        ..auth.clone()
                    }
                )
                .is_none()
            );
            let store = ConfigStore::new(root);
            let config = store.load().unwrap();
            let restarted = Request {
                store: &store,
                config: &config,
                ..*r
            };
            let other = Request {
                account: &config.accounts[1],
                ..restarted
            };
            assert_eq!(
                other.enroll(path, |_, _, _| unreachable!()),
                Err(State::RuntimeConflict)
            );
            assert!(due_accounts_now(root, &|| clock.get()).is_empty());
            assert_eq!(
                restarted.refresh(g, false, |_, _, _| unreachable!()),
                Err(State::Changed)
            );
            clock.set(1000 + i64::from(config.refresh_seconds));
            assert_eq!(
                due_accounts_now(root, &|| clock.get()),
                vec![(r.account.clone(), g)]
            );
            let refreshed = restarted
                .refresh(g, false, |exe, _, pin| {
                    assert_eq!(pin, Some([7; 32]));
                    assert_eq!(exe, Path::new(path));
                    reading(p, clock.get(), 20)
                })
                .unwrap();
            assert_eq!(
                cache::read_snapshot(root, p, id).unwrap().metrics,
                refreshed.metrics
            );
            assert!(due_accounts_now(root, &|| clock.get()).is_empty());
            assert_eq!(
                refresh_now(root, &store, &config, r.account, g + 1, r.now),
                Err(State::Changed)
            );
            let stale = r
                .refresh(g, true, |_, _, _| {
                    (reading(p, clock.get(), 100).0, Some([8; 32]))
                })
                .unwrap();
            assert_eq!(stale.status, "needs_auth");
            assert_eq!(stale.metrics, refreshed.metrics);
            assert_eq!(approved_path(root, &auth), None);
            clock.set(50000);
            assert!(due_accounts_now(root, &|| clock.get()).is_empty());
            assert_eq!(
                r.refresh(g, true, |_, _, _| unreachable!()),
                Err(State::RuntimeChanged)
            );
            disable(root, &store, id).unwrap();
            assert!(!binding_path(root, id).exists());
            assert!(coordination::generation_for(root, p, id).is_none());
            if p == Provider::Codex {
                assert!(cache::read_snapshot(root, p, id).is_none());
            }
            let next = grant(r, path);
            assert!(next.generation > g);
            let service = crate::connections::service(root.to_owned());
            assert!(matches!(
                service(Job::RefreshRuntime(r.account.clone(), g)),
                Err(State::Changed)
            ));
        });
    }
}

#[test]
fn unregistered_runtimes_never_follow_moved_files_or_replacements() {
    for provider in [Provider::Codex, Provider::GithubCopilot] {
        for change in ["moved", "replaced", "corrupt"] {
            fixture(provider, |r, path, clock| {
                let auth = grant(r, path);
                match change {
                    "moved" => fs::rename(path, r.root.join("next.exe")).unwrap(),
                    "replaced" => fs::write(path, b"replacement").unwrap(),
                    _ => fs::write(binding_path(r.root, auth.account_id), b"invalid").unwrap(),
                }
                clock.set(2500);
                let result = r
                    .refresh_with_registry(
                        auth.generation,
                        false,
                        || unreachable!("ordinary files must not search for packages"),
                        |_, _, _| unreachable!(),
                    )
                    .unwrap();
                assert_eq!(result.status, "needs_auth");
                assert!(approved_path(r.root, &auth).is_none());
                assert!(due_accounts_now(r.root, &|| 50000).is_empty());
            });
        }
    }
}

#[test]
fn pinned_runtime_in_use_waits_but_still_checks_its_digest_after_unlock() {
    use std::os::windows::fs::OpenOptionsExt;
    for provider in [Provider::Codex, Provider::GithubCopilot] {
        fixture(provider, |r, path, clock| {
            let auth = grant(r, path);
            let lock = File::options().read(true).share_mode(0).open(path).unwrap();
            clock.set(2000);
            let busy = r
                .refresh(auth.generation, false, |_, _, _| unreachable!())
                .unwrap();
            assert_eq!(busy.status, "waiting");
            assert_eq!(approved_path(r.root, &auth).as_deref(), Some(path));
            drop(lock);
            fs::write(path, b"replacement").unwrap();
            clock.set(3000);
            let denied = r
                .refresh(auth.generation, false, |_, _, _| unreachable!())
                .unwrap();
            assert_eq!(denied.status, "needs_auth");
        });
    }
}

#[test]
fn late_results_after_revocation_are_discarded() {
    for p in [Provider::Codex, Provider::GithubCopilot] {
        fixture(p, |r, path, clock| {
            let auth = grant(r, path);
            clock.set(2500);
            let current = r.refresh(auth.generation, false, |_, _, _| {
                disable(r.root, r.store, r.account.id).unwrap();
                reading(p, clock.get(), 99)
            });
            assert_eq!(current, Err(State::Changed));
            assert!(
                cache::read_snapshot(r.root, p, r.account.id)
                    .is_none_or(|s| s.last_success_unix == Some(1000))
            );
            assert!(coordination::load_authorizations(r.root).is_empty());
        });
    }
}

#[test]
fn paused_login_cannot_be_reactivated_by_a_test_or_manual_refresh() {
    for p in [Provider::Codex, Provider::GithubCopilot] {
        fixture(p, |r, path, clock| {
            let auth = grant(r, path);
            clock.set(2000);
            let stale = r
                .refresh(auth.generation, false, |_, _, _| failed("needs_auth"))
                .unwrap();
            assert_eq!(stale.status, "needs_auth");
            assert!(stale.stale && stale.last_success_unix == Some(1000));
            let service = crate::connections::service(r.root.to_owned());
            assert!(matches!(
                service(Job::Test(r.account.clone(), path.into())),
                Err(State::RuntimeConflict)
            ));
            assert!(matches!(
                service(Job::RefreshRuntime(r.account.clone(), auth.generation)),
                Err(State::RuntimeChanged)
            ));
            let schedule = coordination::load_schedule(r.root, p, r.account.id).unwrap();
            assert!(schedule.paused_until_reauth);
            assert!(due_accounts_now(r.root, &|| 50000).is_empty());
            disable(r.root, r.store, r.account.id).unwrap();
            let next = grant(r, path);
            assert!(next.generation > auth.generation);
            assert_eq!(approved_path(r.root, &next).as_deref(), Some(path));
        });
    }
}

fn verified(p: Provider, metrics: Vec<SafeMetric>, observed: i64) -> Reading {
    let mut login = LoginCheck::new(p, None);
    for _ in 0..2 {
        assert!(login.matches(Some("fictional"), None));
    }
    login.finish(metrics, observed)
}

#[test]
fn expired_codex_windows_cannot_enroll_or_replace_a_good_reading() {
    let p = Provider::Codex;
    let mut metrics = reading(p, 99999, 100).0.metrics;
    let credits = SafeMetric::Cli(CliMetric::CodexCredits {
        limit_id: "codex".into(),
        state: CreditsState::Zero,
        has_credits: Some(true),
        unlimited: Some(false),
        balance: Some(0.into()),
    });
    assert_eq!(verified(p, vec![credits.clone()], 99999).0.status, "ok");
    metrics.push(credits);
    assert_eq!(verified(p, metrics.clone(), 99998).0.status, "ok");
    assert_eq!(verified(p, metrics.clone(), 99999), failed("no_reading"));
    fixture(p, |r, path, clock| {
        clock.set(99999);
        assert_eq!(
            r.enroll(path, |_, _, _| verified(p, metrics.clone(), clock.get())),
            Err(State::NoReading)
        );
        assert!(coordination::load_authorizations(r.root).is_empty());
        clock.set(1000);
        let auth = grant(r, path);
        clock.set(99999);
        let stale = r
            .refresh(auth.generation, false, |_, _, _| {
                verified(p, metrics.clone(), clock.get())
            })
            .unwrap();
        assert_eq!(stale.status, "no_reading");
        assert!(stale.stale && stale.last_success_unix == Some(1000));
        assert_eq!(stale.metrics, reading(p, 1000, 10).0.metrics);
        assert_eq!(approved_path(r.root, &auth).as_deref(), Some(path));
    });
}

#[test]
fn copilot_keeps_explicit_usage_and_only_trusts_future_resets() {
    let p = Provider::GithubCopilot;
    let metrics = reading(p, 99999, 0).0.metrics;
    let current = verified(p, metrics.clone(), 99998).0;
    assert_eq!(current.metrics, metrics);
    let mut result = verified(p, metrics, 99999).0;
    assert_eq!(result.status, "ok");
    let SafeMetric::Copilot(limit) = &mut result.metrics[0] else {
        unreachable!()
    };
    assert_eq!(limit.reset_at_unix, None);
    assert_eq!(limit.used_requests, Some(0));
    limit.remaining_percentage = None;
    assert_eq!(verified(p, result.metrics.clone(), 99999).0.status, "ok");
    let SafeMetric::Copilot(limit) = &mut result.metrics[0] else {
        unreachable!()
    };
    limit.used_requests = None;
    assert_eq!(verified(p, result.metrics, 99999), failed("no_reading"));
}

#[test]
fn unsuccessful_enrollment_never_grants_and_rate_limit_survives_revoke() {
    fixture(Provider::GithubCopilot, |r, path, clock| {
        assert_eq!(
            r.enroll(path, |_, _, _| failed("needs_auth")),
            Err(State::Auth)
        );
        assert!(coordination::load_authorizations(r.root).is_empty());
        assert!(!binding_path(r.root, r.account.id).exists());
        let auth = grant(r, path);
        clock.set(2000);
        let stale = r
            .refresh(auth.generation, false, |_, _, _| failed("timeout"))
            .unwrap();
        assert!(stale.stale && stale.last_success_unix == Some(1000));
        assert!(due_accounts_now(r.root, &|| 2001).is_empty());
        let limited = r
            .refresh(auth.generation, true, |_, _, _| failed("rate_limited"))
            .unwrap();
        assert_eq!(limited.status, "rate_limited");
        assert_eq!(
            r.refresh(auth.generation, true, |_, _, _| unreachable!()),
            Err(State::Limited)
        );
        disable(r.root, r.store, r.account.id).unwrap();
        assert_eq!(
            r.enroll(path, |_, _, _| unreachable!()),
            Err(State::Limited)
        );
    });
}

fn short_name(dir: &Path) -> PathBuf {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let source: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut dest = vec![0u16; 32768];
    // SAFETY: NUL-terminated input, nonoverlapping output and its exact capacity.
    let count = unsafe { GetShortPathNameW(source.as_ptr(), dest.as_mut_ptr(), dest.len() as u32) };
    assert!((1..dest.len() as u32).contains(&count));
    PathBuf::from(String::from_utf16(&dest[..count as usize]).unwrap())
}

#[test]
fn same_version_refresh_replaces_legacy_alias_with_long_path() {
    fixture(Provider::Codex, |r, _, clock| {
        let old = packaged_codex(r.root, "1.0.0.0");
        let auth = grant(r, old.to_str().unwrap());
        let mut binding = program_binding(r.root, &auth);
        let alias = short_name(old.parent().unwrap()).join("codex.exe");
        let short_dir = package_root(&alias).unwrap();
        if short_dir
            .file_name()
            .unwrap()
            .eq_ignore_ascii_case(package_root(&old).unwrap().file_name().unwrap())
        {
            eprintln!("8.3 package alias check skipped: no short names on this volume");
            return;
        }
        binding.path = alias.to_str().unwrap().to_owned();
        let file = binding_path(r.root, auth.account_id);
        fs::write(&file, seal_legacy(&auth, &binding)).unwrap();
        let refresh = |path: &Path| {
            r.refresh_with_registry(
                auth.generation,
                true,
                || package_root(path),
                |exe, _, _| {
                    assert_eq!(exe, path);
                    reading(Provider::Codex, clock.get(), 50)
                },
            )
            .unwrap()
        };
        clock.set(2000);
        assert_eq!(refresh(&old).status, "ok");
        let current = program_binding(r.root, &auth);
        assert_eq!(Path::new(&current.path), old);
        assert_eq!(current.executable, binding.executable);
        assert_eq!(current.identity, binding.identity);
        let bytes = fs::read(&file).unwrap();
        assert_eq!(refresh(&old).status, "ok");
        assert_eq!(fs::read(&file).unwrap(), bytes);
        // Remove the old version from the registration path without relying on alias reuse.
        fs::rename(package_root(&old).unwrap(), r.root.join("retired")).unwrap();
        let next = packaged_codex(r.root, "2.0.0.0");
        clock.set(3000);
        assert_eq!(refresh(&next).status, "ok");
        assert_eq!(approved_path(r.root, &auth).as_deref(), next.to_str());
    });
}

#[test]
fn previous_short_parent_still_identifies_the_same_store_installation() {
    fixture(Provider::Codex, |r, _, clock| {
        let parent = r.root.join("A long local folder");
        let old = packaged_codex(&parent, "1.0.0.0");
        let short = short_name(&parent).join(old.strip_prefix(&parent).unwrap());
        let auth = grant(r, short.to_str().unwrap());
        let mut original = program_binding(r.root, &auth);
        assert_eq!(Path::new(&original.path), old);
        // Reproduce a pre-upgrade grant that persisted the literal short name.
        original.path = short.to_str().unwrap().to_owned();
        fs::write(
            binding_path(r.root, auth.account_id),
            seal_legacy(&auth, &original),
        )
        .unwrap();
        fs::remove_file(&old).unwrap();
        let next = packaged_codex(&parent, "2.0.0.0");
        clock.set(2000);
        let result = r
            .refresh_with_registry(
                auth.generation,
                false,
                || package_root(&next),
                |exe, _, _| {
                    assert_eq!(exe, next);
                    reading(Provider::Codex, clock.get(), 50)
                },
            )
            .unwrap();
        assert_eq!(result.status, "ok");
        assert_eq!(approved_path(r.root, &auth).as_deref(), next.to_str());
    });
}

#[test]
fn windows_short_folder_names_match_only_the_same_program() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("A long local folder");
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("codex.exe");
    fs::write(&exe, b"demo").unwrap();
    let short = short_name(&dir).join("codex.exe");
    let raw = short.to_str().unwrap();
    assert!(inspect_executable(Provider::Codex, raw).is_ok());
    assert!(!same_local_path(
        raw,
        dir.join("other.exe").to_str().unwrap()
    ));
}
