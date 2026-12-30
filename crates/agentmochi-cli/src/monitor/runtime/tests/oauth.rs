use super::*;
use crate::codex_oauth::tests::{Fake, USAGE, login};

fn with_login(
    reply: &dyn Fn() -> (u16, &'static str),
    test: impl FnOnce(&Request<'_>, &Path, &Cell<i64>, &Fake<'_>),
) {
    fixture(Provider::Codex, |r, path, clock| {
        fs::remove_file(path).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        login(home, "user-a", "work-a", 4000);
        let fake = Fake::new(reply);
        let request = Request {
            oauth: codex_oauth::Reader {
                home: &|| Some(home.into()),
                transport: &fake,
            },
            ..*r
        };
        test(&request, home, clock, &fake);
    });
}

fn second_alias<'a>(r: &Request<'a>) -> Request<'a> {
    Request {
        account: &r.config.accounts[1],
        ..*r
    }
}

fn assert_alias_limited(other: &Request<'_>) {
    for intent in [Intent::CheckOnce, Intent::EnableMonitoring] {
        assert_eq!(other.connect_oauth(intent), Err(State::Limited));
    }
}

fn with_transport<'a>(r: &Request<'a>, transport: &'a dyn Transport) -> Request<'a> {
    Request {
        oauth: codex_oauth::Reader {
            transport,
            ..r.oauth
        },
        ..*r
    }
}

fn refresh_oauth(
    r: &Request<'_>,
    auth: &Authorization,
    manual: bool,
) -> Result<QueryResult, State> {
    r.refresh_with_registry(
        auth.generation,
        manual,
        || panic!("OAuth must not look up a package"),
        |_, _, _| panic!("OAuth must not launch a runtime"),
    )
}

fn authorization(r: &Request<'_>) -> Authorization {
    coordination::load_authorizations(r.root).pop().unwrap()
}

fn samples(r: &Request<'_>) -> usize {
    records::query_history(r.root, Provider::Codex, r.account.id, 10, (r.now)())
        .unwrap()
        .samples
        .len()
}

#[test]
fn a_test_only_produces_a_session_and_a_separate_grant_survives_restart() {
    with_login(&|| (200, USAGE), |r, home, clock, fake| {
        let id = r.account.id;
        let once = r.connect_oauth(Intent::CheckOnce).unwrap();
        assert_eq!(once.status, "ok");
        assert!(coordination::load_authorizations(r.root).is_empty());
        assert!(coordination::load_schedule(r.root, Provider::Codex, id).is_none());
        assert!(cache::read_snapshot(r.root, Provider::Codex, id).is_none());
        assert!(!binding_path(r.root, id).exists());
        assert!(!r.root.join("history.sqlite3").exists());
        let session =
            crate::summary::encode_session_metrics(r.account, 1000, 1360, once.metrics).unwrap();
        assert!(
            !session.contains("MARKER")
                && !session.contains("user-a")
                && !session.contains("work-a")
        );
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        assert!(matches!(
            inspect_grant(r.root, &auth),
            (
                Some(ApprovedRuntime {
                    source: RuntimeSource::CodexOAuth,
                    ..
                }),
                false
            )
        ));
        assert_eq!(samples(r), 1);
        let other = second_alias(r);
        assert_eq!(
            other.connect_oauth(Intent::EnableMonitoring),
            Err(State::RuntimeConflict)
        );
        assert_eq!(
            other.enroll("other.exe", |_, _, _| unreachable!()),
            Err(State::RuntimeConflict)
        );
        assert_eq!(
            r.connect_oauth(Intent::CheckOnce),
            Err(State::RuntimeConflict)
        );
        assert_eq!(fake.calls.get(), 2);
        let store = ConfigStore::new(r.root);
        let config = store.load().unwrap();
        let restarted = Request {
            store: &store,
            config: &config,
            ..*r
        };
        assert_eq!(refresh_oauth(&restarted, &auth, false), Err(State::Changed));
        login(home, "user-a", "work-a", 6000);
        clock.set(1200);
        assert_eq!(
            refresh_oauth(&restarted, &auth, false).unwrap().status,
            "ok"
        );
        clock.set(1210);
        assert_eq!(refresh_oauth(&restarted, &auth, true).unwrap().status, "ok");
        assert_eq!(
            cache::read_snapshot(r.root, Provider::Codex, id)
                .unwrap()
                .last_success_unix,
            Some(1210)
        );
        assert_eq!(samples(r), 3);
        assert_eq!(fake.calls.get(), 4);
        disable(r.root, r.store, id).unwrap();
        assert!(cache::read_snapshot(r.root, Provider::Codex, id).is_none());
        assert!(!binding_path(r.root, id).exists());
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        assert_eq!(refresh_oauth(r, &auth, true), Err(State::Changed));
        assert_eq!(fake.calls.get(), 5);
    });
}

#[test]
fn expiration_waits_and_new_identity_pauses_without_writing_another_sample() {
    with_login(&|| (200, USAGE), |r, home, clock, fake| {
        let first = r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        clock.set(1200);
        login(home, "user-a", "work-a", 1200);
        let waiting = refresh_oauth(r, &auth, false).unwrap();
        assert_eq!(waiting.status, "waiting");
        assert_eq!(waiting.metrics, first.metrics);
        let reopened = crate::connections::inspect(r.root, r.store)
            .unwrap()
            .entries
            .remove(0);
        assert!(!reopened.paused && reopened.runtime.unwrap().retrying);
        assert_eq!(fake.calls.get(), 1);
        clock.set(1500);
        login(home, "user-a", "work-a", 3100);
        assert_eq!(refresh_oauth(r, &auth, false).unwrap().status, "ok");
        assert!(!inspect_grant(r.root, &auth).0.unwrap().retrying);
        login(home, "user-a", "work-b", 3100);
        clock.set(1600);
        let stopped = refresh_oauth(r, &auth, true).unwrap();
        assert_eq!(stopped.status, "needs_auth");
        assert_eq!(stopped.last_success_unix, Some(1500));
        assert!(stopped.stale);
        assert_eq!(samples(r), 2);
        let row = crate::connections::inspect(r.root, r.store)
            .unwrap()
            .entries
            .remove(0);
        assert!(row.paused && row.monitoring);
        assert!(matches!(
            row.runtime.unwrap().source,
            RuntimeSource::CodexOAuth
        ));
        assert_eq!(refresh_oauth(r, &auth, true), Err(State::RuntimeChanged));
        assert!(due_accounts_now(r.root, &|| 5000).is_empty());
        assert_eq!(fake.calls.get(), 2);
    });
}

#[test]
fn a_different_alias_can_only_test_and_must_share_the_service_wait() {
    let status = Cell::new(200);
    with_login(&|| (status.get(), USAGE), |r, _, clock, fake| {
        let other = second_alias(r);
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        assert_eq!(
            other.connect_oauth(Intent::EnableMonitoring),
            Err(State::RuntimeConflict)
        );
        assert_eq!(other.connect_oauth(Intent::CheckOnce).unwrap().status, "ok");
        assert_eq!(samples(&other), 0);
        assert_eq!(authorization(r), auth);
        status.set(429);
        assert_eq!(other.connect_oauth(Intent::CheckOnce), Err(State::Limited));
        clock.set(1500);
        assert!(due_accounts_now(r.root, &|| clock.get()).is_empty());
        let report = list(r.root, r.store, &|| clock.get()).unwrap();
        let monitored = report.lines().find(|l| l.contains("monitor=on")).unwrap();
        assert!(monitored.contains("wait_seconds=400") && monitored.contains("next_attempt=1900"));
        let mut until = None;
        assert!(due_accounts(r.root, &|| 1500, &mut until).is_empty());
        assert_eq!(until, Some(1900));
        assert!(due_accounts(r.root, &|| 1899, &mut until).is_empty());
        assert_eq!(due_accounts(r.root, &|| 1900, &mut until).len(), 1);
        assert_eq!(refresh_oauth(r, &auth, true), Err(State::Limited));
        disable(r.root, r.store, r.account.id).unwrap();
        assert_eq!(
            r.connect_oauth(Intent::EnableMonitoring),
            Err(State::Limited)
        );
        assert_eq!(
            r.enroll("not-a-real-program", |_, _, _| unreachable!()),
            Err(State::Limited)
        );
        status.set(200);
        assert_eq!(fake.calls.get(), 3);
        clock.set(1900);
        assert_eq!(
            r.connect_oauth(Intent::EnableMonitoring).unwrap().status,
            "ok"
        );
        assert_eq!(fake.calls.get(), 4);
    });
}

fn limited_schedule(seconds: u64) -> AccountSchedule {
    let mut schedule = AccountSchedule::new(0, 180, 1000);
    schedule.record(
        1000,
        AttemptOutcome::RateLimited {
            retry_after_seconds: Some(seconds),
        },
        0,
    );
    schedule
}

#[test]
fn later_legacy_alias_cooldown_wins_even_after_a_rollback() {
    with_login(&|| (200, USAGE), |r, _, clock, fake| {
        let other = second_alias(r);
        let old = limited_schedule(900);
        coordination::save_schedule(r.root, Provider::Codex, r.account.id, &old).unwrap();
        clock.set(1899);
        assert_alias_limited(&other);
        coordination::save_codex_limit(r.root, &limited_schedule(600)).unwrap();
        let waits = || {
            coordination::codex_deadlines_excluding_account(
                r.root,
                r.config,
                other.account.id,
                || 1500,
            )
        };
        assert_eq!(waits().next(), Some(1600));
        assert_eq!(waits().max(), Some(1900));
        assert_alias_limited(&other);
        assert_eq!(fake.calls.get(), 0);
        clock.set(1900);
        assert!(other.connect_oauth(Intent::EnableMonitoring).is_ok());
        assert_eq!(fake.calls.get(), 1);
    });
}

#[test]
fn deleting_the_only_rate_limited_legacy_alias_keeps_the_service_wait() {
    with_login(&|| (200, USAGE), |r, _, clock, fake| {
        let id = r.account.id;
        coordination::save_schedule(r.root, Provider::Codex, id, &limited_schedule(900)).unwrap();
        clock.set(1899);
        crate::accounts::delete(r.root, r.store, id, &|_, _| true, clock.get()).unwrap();
        assert!(coordination::load_schedule(r.root, Provider::Codex, id).is_none());
        let config = r.store.load().unwrap();
        let remaining = Request {
            config: &config,
            account: &config.accounts[0],
            ..*r
        };
        assert_alias_limited(&remaining);
        assert_eq!(fake.calls.get(), 0);
        clock.set(1900);
        assert!(remaining.connect_oauth(Intent::CheckOnce).is_ok());
        assert_eq!(fake.calls.get(), 1);
    });
}

#[test]
fn same_login_renewal_can_displace_a_401_but_never_a_foreign_usage_reply() {
    let foreign = r#"{"account_id":"work-b","credits":{"balance":"42"}}"#;
    for reply in [(401, USAGE), (200, foreign)] {
        with_login(&|| (200, USAGE), |r, home, clock, _| {
            let first = r.connect_oauth(Intent::EnableMonitoring).unwrap();
            let auth = authorization(r);
            let renew = || {
                login(home, "user-a", "work-a", 6000);
                reply
            };
            let fake = Fake::new(&renew);
            let rotated = with_transport(r, &fake);
            clock.set(1200);
            let stale = refresh_oauth(&rotated, &auth, false).unwrap();
            assert!(stale.stale && stale.last_success_unix == Some(1000));
            assert_eq!(stale.metrics, first.metrics);
            assert_eq!(samples(r), 1);
            if reply.0 == 401 {
                assert_eq!(stale.status, "waiting");
                assert!(!inspect_grant(r.root, &auth).1);
                clock.set(1500);
                assert_eq!(refresh_oauth(r, &auth, false).unwrap().status, "ok");
                assert_eq!(samples(r), 2);
            } else {
                assert_eq!(stale.status, "needs_auth");
                assert!(inspect_grant(r.root, &auth).1);
                assert_eq!(
                    refresh_oauth(&rotated, &auth, true),
                    Err(State::RuntimeChanged)
                );
            }
            assert_eq!(fake.calls.get(), 1);
        });
    }
}

#[test]
fn first_test_limit_cannot_be_bypassed_with_a_second_alias() {
    with_login(&|| (429, USAGE), |r, _, _, fake| {
        let other = second_alias(r);
        assert_eq!(r.connect_oauth(Intent::CheckOnce), Err(State::Limited));
        assert_alias_limited(&other);
        assert_eq!(fake.calls.get(), 1);
    });
}

#[test]
fn switching_workspace_on_a_failed_request_pauses_and_preserves_any_cooldown() {
    for code in [429, 503] {
        with_login(&|| (200, USAGE), |r, home, clock, _| {
            let first = r.connect_oauth(Intent::EnableMonitoring).unwrap();
            let auth = authorization(r);
            let switch = || {
                login(home, "user-a", "work-b", 6000);
                (code, USAGE)
            };
            let fake = Fake::new(&switch);
            let changed = with_transport(r, &fake);
            clock.set(1200);
            let stale = refresh_oauth(&changed, &auth, false).unwrap();
            assert_eq!(stale.status, "needs_auth");
            assert_eq!(stale.metrics, first.metrics);
            assert!(inspect_grant(r.root, &auth).1);
            assert_eq!(samples(r), 1);
            login(home, "user-a", "work-a", 6000);
            assert_eq!(refresh_oauth(r, &auth, true), Err(State::RuntimeChanged));
            disable(r.root, r.store, r.account.id).unwrap();
            if code == 429 {
                assert_eq!(r.connect_oauth(Intent::CheckOnce), Err(State::Limited));
                clock.set(2100);
            }
            assert_eq!(r.connect_oauth(Intent::CheckOnce).unwrap().status, "ok");
        })
    }
}

#[test]
fn retry_after_is_shared_across_test_background_manual_and_reauthorization() {
    let status = Cell::new(429);
    with_login(&|| (status.get(), USAGE), |r, _, clock, fake| {
        assert_eq!(r.connect_oauth(Intent::CheckOnce), Err(State::Limited));
        clock.set(1899);
        assert_eq!(
            r.connect_oauth(Intent::EnableMonitoring),
            Err(State::Limited)
        );
        assert_eq!(fake.calls.get(), 1);
        clock.set(1900);
        status.set(200);
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        clock.set(2100);
        status.set(429);
        let stale = refresh_oauth(r, &auth, false).unwrap();
        assert_eq!(stale.status, "rate_limited");
        assert!(stale.stale && stale.last_success_unix == Some(1900));
        clock.set(2999);
        assert_eq!(refresh_oauth(r, &auth, true), Err(State::Limited));
        assert_eq!(refresh_oauth(r, &auth, false), Err(State::Changed));
        disable(r.root, r.store, r.account.id).unwrap();
        assert_eq!(
            r.connect_oauth(Intent::EnableMonitoring),
            Err(State::Limited)
        );
        assert_eq!(r.connect_oauth(Intent::CheckOnce), Err(State::Limited));
        assert_eq!(fake.calls.get(), 3);
        clock.set(3000);
        status.set(200);
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        assert_eq!(fake.calls.get(), 4);
    });
}

#[test]
fn oauth_timeout_keeps_the_last_success_and_allows_a_retry() {
    struct Timeout;
    impl Transport for Timeout {
        fn get(&self, _: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
            Err(TransportError::Timeout)
        }
    }
    with_login(&|| (200, USAGE), |r, _, clock, _| {
        let offline = with_transport(r, &Timeout);
        assert_eq!(
            offline.connect_oauth(Intent::CheckOnce),
            Err(State::Timeout)
        );
        let first = r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        clock.set(1200);
        let stale = refresh_oauth(&offline, &auth, false).unwrap();
        assert_eq!(stale.status, "timeout");
        assert_eq!(stale.metrics, first.metrics);
        assert_eq!(stale.last_success_unix, Some(1000));
        assert_eq!(samples(r), 1);
        assert_eq!(refresh_oauth(r, &auth, true).unwrap().status, "ok");
    });
}

#[test]
fn service_errors_do_not_look_like_zero_usage_or_discard_the_old_reading() {
    for (status, body, paused) in [
        (401, USAGE, true),
        (403, USAGE, true),
        (302, USAGE, false),
        (503, USAGE, false),
        (
            200,
            r#"{"error":"secret","credits":{"balance":"0"}}"#,
            false,
        ),
        (
            200,
            r#"{"user_id":"other","credits":{"balance":"0"}}"#,
            true,
        ),
    ] {
        let fail = Cell::new(false);
        with_login(
            &|| {
                if fail.get() {
                    (status, body)
                } else {
                    (200, USAGE)
                }
            },
            |r, _, clock, fake| {
                let first = r.connect_oauth(Intent::EnableMonitoring).unwrap();
                let auth = authorization(r);
                clock.set(1200);
                fail.set(true);
                let stale = refresh_oauth(r, &auth, true).unwrap();
                assert!(stale.stale);
                assert_eq!(stale.last_success_unix, first.last_success_unix);
                assert_eq!(stale.metrics, first.metrics);
                assert_eq!(samples(r), 1);
                assert_eq!(
                    coordination::load_schedule(r.root, auth.provider, auth.account_id)
                        .unwrap()
                        .paused_until_reauth,
                    paused
                );
                assert_eq!(fake.calls.get(), 2);
            },
        );
    }
}

#[test]
fn changes_to_config_before_the_first_read_commits_cancel_enrollment() {
    fixture(Provider::Codex, |r, _, _| {
        let home = tempfile::tempdir().unwrap();
        login(home.path(), "user-a", "work-a", 4000);
        let rename = || {
            crate::accounts::rename(r.store, r.account.id, "Renamed").unwrap();
            (200, USAGE)
        };
        let fake = Fake::new(&rename);
        let request = Request {
            oauth: codex_oauth::Reader {
                transport: &fake,
                home: &|| Some(home.path().into()),
            },
            ..*r
        };
        assert_eq!(
            request.connect_oauth(Intent::EnableMonitoring),
            Err(State::Changed)
        );
        assert!(coordination::load_authorizations(r.root).is_empty());
        assert!(!binding_path(r.root, r.account.id).exists());
        assert!(!r.root.join("history.sqlite3").exists());
    });
}

#[test]
fn a_revoked_request_can_only_leave_the_shared_service_deadline() {
    with_login(&|| (200, USAGE), |r, _, clock, _| {
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        let revoke = || {
            disable(r.root, r.store, r.account.id).unwrap();
            (429, USAGE)
        };
        let fake = Fake::new(&revoke);
        let revoked = with_transport(r, &fake);
        clock.set(1200);
        assert_eq!(refresh_oauth(&revoked, &auth, true), Err(State::Changed));
        assert!(coordination::load_authorizations(r.root).is_empty());
        assert!(cache::read_snapshot(r.root, Provider::Codex, r.account.id).is_none());
        assert_eq!(samples(r), 1);
        let other = second_alias(r);
        assert_eq!(other.connect_oauth(Intent::CheckOnce), Err(State::Limited));
        clock.set(2100);
        assert_eq!(other.connect_oauth(Intent::CheckOnce).unwrap().status, "ok");
    });
}

#[test]
fn revocation_in_flight_wins_and_other_providers_cannot_query_oauth() {
    with_login(&|| (200, USAGE), |r, _, clock, _| {
        r.connect_oauth(Intent::EnableMonitoring).unwrap();
        let auth = authorization(r);
        let revoke = || {
            disable(r.root, r.store, r.account.id).unwrap();
            (200, USAGE)
        };
        let fake = Fake::new(&revoke);
        let revoked = with_transport(r, &fake);
        clock.set(1200);
        assert_eq!(refresh_oauth(&revoked, &auth, true), Err(State::Changed));
        assert_eq!(fake.calls.get(), 1);
        assert!(coordination::load_authorizations(r.root).is_empty());
        assert!(!binding_path(r.root, r.account.id).exists());
        assert!(cache::read_snapshot(r.root, Provider::Codex, r.account.id).is_none());
        assert_eq!(samples(r), 1);
    });
    fixture(Provider::GithubCopilot, |r, _, _| {
        assert_eq!(
            r.connect_oauth(Intent::EnableMonitoring),
            Err(State::Unsupported)
        );
        assert_eq!(r.connect_oauth(Intent::CheckOnce), Err(State::Unsupported));
    });
}
