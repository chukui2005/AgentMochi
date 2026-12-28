use agentmochi_core::scheduler::{
    AccountSchedule, AttemptOutcome, Clock, FixedClock, MAX_BACKOFF_SECONDS, MAX_FAILURES,
    Scheduler, backoff_delay,
};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn rate_limit_retry_after_is_not_bypassed_at_599_and_recovers_at_600() {
    let clock = FixedClock(1_000);
    let mut schedule = AccountSchedule::new(1, 180, clock.now_unix());
    assert!(schedule.is_due(clock.now_unix()));
    schedule.record(
        1_000,
        AttemptOutcome::RateLimited {
            retry_after_seconds: Some(600),
        },
        0,
    );
    assert!(!schedule.is_due(1_599));
    assert_eq!(schedule.wait_seconds(1_599), Some(1));
    assert!(schedule.is_due(1_600));
    schedule.record(1_600, AttemptOutcome::Success, 0);
    assert_eq!(schedule.failures, 0);
    assert_eq!(schedule.last_success_unix, Some(1_600));
    assert!(!schedule.is_due(1_779));
    assert!(schedule.is_due(1_780));
}

#[test]
fn network_backoff_starts_at_config_interval_and_caps_at_30_minutes() {
    let mut schedule = AccountSchedule::new(1, 180, 0);
    let expected = [
        (1, 180),
        (2, 360),
        (3, 720),
        (4, 1440),
        (5, 1800),
        (6, 1800),
    ];
    let mut now = 0;
    for (failures, base) in expected {
        schedule.record(now, AttemptOutcome::NetworkFailure, 0);
        assert_eq!(schedule.failures, failures);
        let next = schedule.next_attempt_unix.unwrap();
        assert_eq!(next - now, base);
        now = next;
    }
    assert!(backoff_delay(180, 1, u64::MAX) <= MAX_BACKOFF_SECONDS);
    assert!(backoff_delay(180, 1, 0) <= backoff_delay(180, 1, 1_000));
    assert_eq!(backoff_delay(180, 1, 0), 180);
    assert_eq!(backoff_delay(180, 2, 0), 360);
    assert_eq!(backoff_delay(1, 20, 0), MAX_BACKOFF_SECONDS);
    // 成功后复位，下一次退避重新从基础值开始。
    schedule.record(now, AttemptOutcome::Success, 0);
    assert_eq!(schedule.failures, 0);
    let after_success = schedule.next_attempt_unix.unwrap();
    schedule.record(after_success, AttemptOutcome::NetworkFailure, 0);
    assert_eq!(schedule.next_attempt_unix.unwrap() - after_success, 180);
    for _ in 0..200 {
        schedule.record(after_success, AttemptOutcome::NetworkFailure, 0);
    }
    assert_eq!(schedule.failures, MAX_FAILURES);
    assert!(schedule.is_valid());
}

#[test]
fn auth_failure_pauses_until_reauth_refreshes_generation() {
    let mut schedule = AccountSchedule::new(3, 180, 100);
    schedule.record(100, AttemptOutcome::AuthFailure, 0);
    assert!(schedule.paused_until_reauth);
    assert!(!schedule.is_due(100_000));
    assert_eq!(schedule.wait_seconds(100_000), None);
    assert!(schedule.is_valid());
    schedule.authorize(4, 200);
    assert_eq!(schedule.generation, 4);
    assert!(!schedule.paused_until_reauth);
    assert!(schedule.is_due(200));
    assert!(schedule.is_valid());
}

#[test]
fn paused_account_stays_idle_across_one_off_results_and_refresh_changes() {
    let mut schedule = AccountSchedule::new(1, 180, 100);
    schedule.record(100, AttemptOutcome::AuthFailure, 0);
    for (time, outcome) in [
        (110, AttemptOutcome::NetworkFailure),
        (120, AttemptOutcome::OtherFailure),
        (130, AttemptOutcome::Success),
    ] {
        schedule.record(time, outcome, 0);
        assert_eq!(schedule.last_attempt_unix, Some(time));
        assert_eq!(schedule.last_outcome, Some(outcome));
        assert!(schedule.paused_until_reauth);
        assert_eq!(schedule.next_attempt_unix, None);
    }
    schedule.set_refresh_seconds(60);
    assert_eq!(schedule.last_success_unix, Some(130));
    assert_eq!(schedule.next_attempt_unix, None);
    schedule.record_retry_later(140);
    assert_eq!(schedule.next_attempt_unix, None);
    schedule.authorize(2, 150);
    assert!(schedule.is_due(150));
}

#[test]
fn paused_rate_limit_without_retry_after_keeps_backoff_across_reauth() {
    let mut schedule = AccountSchedule::new(1, 180, 100);
    schedule.record(100, AttemptOutcome::AuthFailure, 0);
    schedule.record(
        110,
        AttemptOutcome::RateLimited {
            retry_after_seconds: None,
        },
        0,
    );
    assert_eq!(schedule.manual_rate_limit_wait(110), Some(360));
    assert_eq!(schedule.wait_seconds(110), None);
    assert!(!schedule.is_due(470));
    schedule.authorize(2, 200);
    assert_eq!(schedule.wait_seconds(469), Some(1));
    assert!(schedule.is_due(470));
}

#[test]
fn reauth_does_not_bypass_rate_limit_and_manual_only_checks_rate_limit() {
    let mut schedule = AccountSchedule::new(1, 180, 1_000);
    schedule.record(
        1_000,
        AttemptOutcome::RateLimited {
            retry_after_seconds: Some(600),
        },
        0,
    );
    schedule.authorize(2, 1_100);
    assert_eq!(schedule.generation, 2);
    assert!(!schedule.is_due(1_599));
    assert_eq!(schedule.manual_rate_limit_wait(1_599), Some(1));
    assert!(schedule.is_due(1_600));
    assert_eq!(schedule.manual_rate_limit_wait(1_600), None);
    // 普通成功间隔只约束后台，不阻止手动刷新。
    schedule.record(1_600, AttemptOutcome::Success, 0);
    assert!(!schedule.is_due(1_700));
    assert_eq!(schedule.manual_rate_limit_wait(1_700), None);
    // 网络失败退避也不阻止手动刷新。
    schedule.record(1_600, AttemptOutcome::NetworkFailure, 0);
    assert!(!schedule.is_due(1_700));
    assert_eq!(schedule.manual_rate_limit_wait(1_700), None);
}

#[test]
fn revoke_stops_scheduling_and_keeps_last_success() {
    let mut schedule = AccountSchedule::new(1, 180, 0);
    schedule.record(0, AttemptOutcome::Success, 0);
    schedule.revoke();
    assert!(!schedule.is_due(10_000));
    assert_eq!(schedule.next_attempt_unix, None);
    assert_eq!(schedule.last_success_unix, Some(0));
}

#[test]
fn refresh_interval_change_recomputes_success_next_attempt() {
    let mut schedule = AccountSchedule::new(1, 180, 1_000);
    schedule.record(1_000, AttemptOutcome::Success, 0);
    assert_eq!(schedule.next_attempt_unix, Some(1_180));
    schedule.set_refresh_seconds(60);
    assert_eq!(schedule.refresh_seconds, 60);
    assert_eq!(schedule.next_attempt_unix, Some(1_060));
    assert!(schedule.is_due(1_060));
    assert!(!schedule.is_due(1_059));
    // 非成功状态只更新后续间隔，不改变已排定的等待。
    schedule.record(
        1_060,
        AttemptOutcome::RateLimited {
            retry_after_seconds: Some(600),
        },
        0,
    );
    schedule.set_refresh_seconds(30);
    assert_eq!(schedule.next_attempt_unix, Some(1_660));
}

#[test]
fn scheduler_tracks_accounts_independently_with_injected_clock() {
    let clock = FixedClock(1_000);
    let mut scheduler = Scheduler::new(180);
    scheduler.authorize(1, 1, clock.now_unix());
    scheduler.authorize(2, 1, clock.now_unix());
    assert_eq!(scheduler.due(clock.now_unix()), vec![1, 2]);

    scheduler.record(
        1,
        clock.now_unix(),
        AttemptOutcome::RateLimited {
            retry_after_seconds: Some(600),
        },
        0,
    );
    scheduler.record(2, clock.now_unix(), AttemptOutcome::Success, 0);
    assert!(scheduler.due(1_179).is_empty());
    assert_eq!(scheduler.due(1_180), vec![2]);
    assert_eq!(scheduler.due(1_599), vec![2]);
    assert_eq!(scheduler.next_wake_unix(1_599), Some(1_599));
    assert_eq!(scheduler.due(1_600), vec![1, 2]);

    scheduler.authorize(2, 2, 1_200);
    assert_eq!(scheduler.due(1_200), vec![2]);
    scheduler.revoke(1);
    assert_eq!(scheduler.due(1_600), vec![2]);
    assert!(!scheduler.record(99, 1_600, AttemptOutcome::Success, 0));
}

#[test]
fn schedule_serialization_round_trips_and_rejects_bad_fields() {
    let mut schedule = AccountSchedule::new(7, 180, 500);
    schedule.record(
        500,
        AttemptOutcome::RateLimited {
            retry_after_seconds: Some(30),
        },
        0,
    );
    let json = serde_json::to_string(&schedule).unwrap();
    let decoded: AccountSchedule = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, schedule);
    let mut bad = schedule.clone();
    bad.refresh_seconds = 0;
    assert!(!bad.is_valid());
    let mut bad_failures = schedule.clone();
    bad_failures.failures = MAX_FAILURES + 1;
    assert!(!bad_failures.is_valid());
    // 固定时钟与系统时钟都可用。
    assert_eq!(FixedClock(42).now_unix(), 42);
    assert!(
        agentmochi_core::scheduler::SystemClock.now_unix()
            > SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                - 2
    );
}
