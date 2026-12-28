use super::*;
use crate::report::{CliMetric, SafeMetric};
use crate::runtime_reading::{LoginCheck, failed};
use agentmochi_adapters::{CopilotMetricKind, CopilotQuotaLimit, CreditsState};
use agentmochi_windows::connections::Job;
use std::cell::Cell;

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
    let root = temp.path();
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
                refresh_now(root, &store, &config, r.account, "other.exe", r.now),
                Err(State::RuntimeChanged)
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
            assert!(r.refresh(g, true, |_, _, _| unreachable!()).is_err());
        });
    }
}

#[test]
fn changed_executable_and_corrupted_grants_cannot_launch() {
    for corrupted in [false, true] {
        fixture(Provider::Codex, |r, path, clock| {
            let auth = grant(r, path);
            if corrupted {
                fs::write(binding_path(r.root, auth.account_id), b"invalid").unwrap();
            } else {
                fs::write(path, b"replacement").unwrap();
            }
            clock.set(2500);
            let result = r
                .refresh(auth.generation, false, |_, _, _| unreachable!())
                .unwrap();
            assert_eq!(result.status, "needs_auth");
            assert!(approved_path(r.root, &auth).is_none());
            assert!(due_accounts_now(r.root, &|| 50000).is_empty());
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
                service(Job::RefreshRuntime(r.account.clone(), path.into())),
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

#[test]
fn windows_short_folder_names_match_only_the_same_program() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("A long local folder");
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("codex.exe");
    fs::write(&exe, b"demo").unwrap();
    let source: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut dest = vec![0u16; 32768];
    // SAFETY: NUL-terminated input, nonoverlapping output and its exact capacity.
    let count = unsafe { GetShortPathNameW(source.as_ptr(), dest.as_mut_ptr(), dest.len() as u32) };
    assert!((1..dest.len() as u32).contains(&count));
    let short =
        PathBuf::from(String::from_utf16(&dest[..count as usize]).unwrap()).join("codex.exe");
    let raw = short.to_str().unwrap();
    assert!(inspect_executable(Provider::Codex, raw).is_some());
    assert!(!same_local_path(
        raw,
        dir.join("other.exe").to_str().unwrap()
    ));
}
