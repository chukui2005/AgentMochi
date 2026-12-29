//! 历史与诊断的 CLI 接线。
//!
//! 写入只保存成功安全读数与白名单诊断；SQLite 失败被忽略，不影响最新快照与退出码。
//! 读取重新解析并校验 `SafeMetric`，不直接透传库内 `metrics_json` 原文。

use agentmochi_core::{
    history::{DiagnosticOutcome, HistoryError, HistoryStore, MAX_QUERY_LIMIT, SampleBatch},
    model::Provider,
    scheduler::AttemptOutcome,
};
use serde::Serialize;
use std::path::Path;

use crate::{
    cache,
    report::{CliMetric, SafeMetric},
};

pub const DEFAULT_HISTORY_LIMIT: usize = 100;
pub const DEFAULT_DIAGNOSTIC_LIMIT: usize = MAX_QUERY_LIMIT;
pub const HISTORY_SCHEMA_VERSION: u32 = 1;
pub const DIAGNOSTICS_SCHEMA_VERSION: u32 = 1;

fn store(root: &Path) -> HistoryStore {
    crate::settings::history_store(root)
}

pub fn canonical_metrics(metrics: &[SafeMetric]) -> Option<String> {
    if metrics.is_empty() {
        return None;
    }
    serde_json::to_string(metrics).ok()
}

/// 历史读取的额外白名单：Claude 只接受两个已知窗口与对应时长。
pub fn metrics_valid_for_history(provider: Provider, metrics: &[SafeMetric]) -> bool {
    if metrics.is_empty() || !cache::metrics_valid(provider, metrics) {
        return false;
    }
    if provider != Provider::ClaudeCode {
        return true;
    }
    metrics.iter().all(|metric| match metric {
        SafeMetric::Cli(CliMetric::Quota {
            limit_id,
            duration_minutes,
            ..
        }) => match limit_id.as_str() {
            "five_hour" => duration_minutes.is_none_or(|minutes| minutes == 300),
            "seven_day" => duration_minutes.is_none_or(|minutes| minutes == 10_080),
            _ => false,
        },
        _ => false,
    })
}

pub fn diagnostic_outcome(attempt: AttemptOutcome) -> DiagnosticOutcome {
    match attempt {
        AttemptOutcome::Success => DiagnosticOutcome::Ok,
        AttemptOutcome::RateLimited { .. } => DiagnosticOutcome::RateLimited,
        AttemptOutcome::NetworkFailure => DiagnosticOutcome::NetworkFailure,
        AttemptOutcome::AuthFailure => DiagnosticOutcome::NeedsAuth,
        AttemptOutcome::OtherFailure => DiagnosticOutcome::Error,
    }
}

/// 记录成功样本与成功诊断；任一步失败都静默忽略。
pub fn record_success(
    root: &Path,
    provider: Provider,
    account_id: u64,
    sampled_unix: i64,
    recorded_unix: i64,
    metrics: &[SafeMetric],
) -> bool {
    if !metrics_valid_for_history(provider, metrics) {
        return false;
    }
    let Some(json) = canonical_metrics(metrics) else {
        return false;
    };
    let store = store(root);
    let inserted = matches!(
        store.record_sample(provider, account_id, sampled_unix, &json),
        Ok(true)
    );
    let _ = store.record_diagnostic(provider, account_id, recorded_unix, DiagnosticOutcome::Ok);
    inserted
}

/// Claude 样本按原始采样时间去重；重复样本不再额外写成功诊断。
pub fn record_success_dedup(
    root: &Path,
    provider: Provider,
    account_id: u64,
    sampled_unix: i64,
    recorded_unix: i64,
    metrics: &[SafeMetric],
) -> bool {
    if !metrics_valid_for_history(provider, metrics) {
        return false;
    }
    let Some(json) = canonical_metrics(metrics) else {
        return false;
    };
    let store = store(root);
    match store.record_sample(provider, account_id, sampled_unix, &json) {
        Ok(true) => {
            let _ =
                store.record_diagnostic(provider, account_id, recorded_unix, DiagnosticOutcome::Ok);
            true
        }
        _ => false,
    }
}

/// 失败只记录白名单诊断；SQLite 故障不影响调用方。
pub fn record_diagnostic(
    root: &Path,
    provider: Provider,
    account_id: u64,
    recorded_unix: i64,
    outcome: DiagnosticOutcome,
) {
    let _ = store(root).record_diagnostic(provider, account_id, recorded_unix, outcome);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistorySampleView {
    pub sampled_unix: i64,
    pub metrics: Vec<SafeMetric>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoryReport {
    pub schema_version: u32,
    pub provider: Provider,
    pub account_id: u64,
    pub samples: Vec<HistorySampleView>,
}

pub fn query_history(
    root: &Path,
    provider: Provider,
    account_id: u64,
    limit: usize,
    now_unix: i64,
) -> Result<HistoryReport, HistoryError> {
    let limit = limit.clamp(1, MAX_QUERY_LIMIT);
    let samples = store(root).latest_samples(provider, account_id, limit, now_unix)?;
    let (samples, _) = validated_samples(
        provider,
        SampleBatch {
            samples,
            ..Default::default()
        },
    );
    Ok(HistoryReport {
        schema_version: HISTORY_SCHEMA_VERSION,
        provider,
        account_id,
        samples,
    })
}

/// Preserve a discontinuity from either validation step without exposing raw rows.
pub(crate) fn validated_samples(
    provider: Provider,
    batch: SampleBatch,
) -> (Vec<HistorySampleView>, Option<i64>) {
    let mut views = Vec::with_capacity(batch.samples.len());
    let mut invalid = batch.newest_invalid_unix;
    for sample in batch.samples {
        if let Ok(metrics) = serde_json::from_str::<Vec<SafeMetric>>(&sample.metrics_json)
            && metrics_valid_for_history(provider, &metrics)
        {
            views.push(HistorySampleView {
                sampled_unix: sample.sampled_unix,
                metrics,
            });
        } else {
            invalid = invalid.max(Some(sample.sampled_unix));
        }
    }
    (views, invalid)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiagnosticView {
    pub provider: Provider,
    pub account_id: u64,
    pub recorded_unix: i64,
    pub outcome: DiagnosticOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiagnosticsReport {
    pub schema_version: u32,
    pub records: Vec<DiagnosticView>,
}

/// 汇总所有配置账号的白名单诊断，按时间倒序并有界截断。
pub fn query_diagnostics(
    root: &Path,
    accounts: &[(Provider, u64)],
    limit: usize,
    now_unix: i64,
) -> Result<DiagnosticsReport, HistoryError> {
    let limit = limit.clamp(1, MAX_QUERY_LIMIT);
    let store = store(root);
    let mut records = Vec::new();
    for (provider, account_id) in accounts {
        let exported = store.export_diagnostics(*provider, *account_id, limit, now_unix)?;
        for record in exported {
            records.push(DiagnosticView {
                provider: record.provider,
                account_id: record.account_id,
                recorded_unix: record.recorded_unix,
                outcome: record.outcome,
            });
        }
    }
    records.sort_by_key(|record| std::cmp::Reverse(record.recorded_unix));
    records.truncate(limit);
    Ok(DiagnosticsReport {
        schema_version: DIAGNOSTICS_SCHEMA_VERSION,
        records,
    })
}
