use super::*;

fn snapshot(metrics: &str) -> LocalData {
    LocalData::Snapshot(cache::Snapshot {
        status: cache::SnapshotStatus::Ok,
        last_success_unix: Some(8 * DAY),
        last_attempt_unix: 8 * DAY,
        metrics: serde_json::from_str(metrics).unwrap(),
    })
}

#[test]
fn only_queries_relevant_time_windows() {
    let now = 8 * DAY + 300;
    let quota = snapshot(
        r#"[{"kind":"quota","limit_id":"primary","duration_minutes":300,"reset_at_unix":700000,"remaining_percent":"42"}]"#,
    );
    let balance = snapshot(r#"[{"kind":"balance","currency":"CNY","available":"9.5"}]"#);
    assert_eq!(forecast_start(&LocalData::None, Provider::Codex, now), None);
    assert_eq!(
        forecast_start(&quota, Provider::Codex, now),
        Some(now - QUOTA_WINDOW_SECONDS)
    );
    assert_eq!(forecast_start(&quota, Provider::Codex, 700_000), None);
    assert_eq!(forecast_start(&balance, Provider::Deepseek, now), Some(DAY));
    assert_eq!(
        forecast_start(&balance, Provider::Deepseek, 9 * DAY),
        Some(2 * DAY)
    );
}

#[test]
fn corrections_and_out_of_order_snapshot_replace_by_second() {
    let mut series = Vec::new();
    for (sampled, value) in [(10, 9), (20, 8), (20, 7), (30, 6), (20, 5), (15, 4)] {
        upsert_quota(
            &mut series,
            sampled,
            Decimal::from(value),
            1000 + i64::from(value),
        );
    }
    let times: Vec<_> = series.iter().map(|p| p.sampled_unix).collect();
    assert_eq!(times, [10, 15, 20, 30]);
    assert_eq!(series[2].remaining_percent, Decimal::from(5));
    assert_eq!(series[2].reset_at_unix, 1005);
}

#[test]
fn compact_balance_preserves_daily_endpoints_corrections_and_recharge() {
    let now = 8 * DAY + 300;
    // A corrected spike must not be treated as a recharge. A real one
    // behind the old 12,000-row cutoff must still invalidate the estimate.
    for spike in [None, Some(6 * DAY + 30), Some(7 * DAY), Some(now)] {
        let mut compact = BalanceSeries::default();
        let mut raw = Vec::new();
        for time in (DAY..=now).step_by(30) {
            let available = Decimal::from(if spike == Some(time) {
                100_000
            } else {
                90_000 - time / 30
            });
            compact.record(time, Decimal::from(110_000), None);
            compact.record(time, available, None);
            raw.push(BalancePoint {
                sampled_unix: time,
                available,
            });
        }
        let points = compact.series();
        assert!(points.len() <= 2 * (BALANCE_DAYS + 1) + 2);
        let forecast = forecast_balance(&points, now);
        assert_eq!(forecast, forecast_balance(&raw, now));
        if spike.is_some() {
            assert_eq!(
                forecast,
                BalanceForecast::Unavailable(ForecastBlocker::RecoveredOrRefund)
            );
        } else {
            assert!(matches!(forecast, BalanceForecast::Estimate(_)));
        }
    }
}

#[test]
fn late_snapshot_keeps_neighbors_and_missing_days_are_not_filled() {
    let now = 8 * DAY + 300;
    let sampled = 3 * DAY + 120;
    let mut compact = BalanceSeries::default();
    for day in 1..=7 {
        if day == 5 {
            continue;
        }
        for i in 0..=5 {
            let time = day * DAY + i * 60;
            let amount = if time == sampled {
                1000
            } else {
                100 - day * 10 - i
            };
            compact.record(time, Decimal::from(amount), Some(sampled));
        }
    }
    let mut points = compact.series();
    upsert_balance(&mut points, sampled, Decimal::from(68));
    assert_eq!(
        forecast_balance(&points, now),
        BalanceForecast::Unavailable(ForecastBlocker::MissingDays)
    );
    // 70 -> 69 -> 70 -> 67 has a rise despite decreasing day endpoints.
    upsert_balance(&mut points, sampled, Decimal::from(70));
    assert_eq!(
        forecast_balance(&points, now),
        BalanceForecast::Unavailable(ForecastBlocker::RecoveredOrRefund)
    );
}
