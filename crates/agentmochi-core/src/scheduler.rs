//! 可注入时钟的账号调度状态机。
//!
//! 只计算下一次允许尝试的时间，不执行任何 I/O。时间单位为 Unix 秒，由调用方注入，
//! 便于离线测试限流、过期、禁用、乱序与恢复。规则：
//! - 成功后按刷新间隔再次尝试；
//! - 429 优先遵守服务端 Retry-After，缺失时按退避处理；
//! - 网络或其他失败按指数退避并加有界抖动，总等待不超过 30 分钟；
//! - 认证失败暂停自动重试，直到重新授权刷新代次；
//! - 撤销后不再调度，旧代次的结果由调用方按代次丢弃。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 退避与等待上限：30 分钟。
pub const MAX_BACKOFF_SECONDS: i64 = 1800;
/// 服务端 Retry-After 的保守上限，与传输层一致。
pub const MAX_RATE_LIMIT_SECONDS: i64 = 86_400;
/// 失败计数上限，避免持久化字段溢出导致整份状态失效。
pub const MAX_FAILURES: u32 = 64;

/// 一次查询尝试的结果分类，只保留安全类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    Success,
    RateLimited { retry_after_seconds: Option<u64> },
    NetworkFailure,
    OtherFailure,
    AuthFailure,
}

impl AttemptOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::RateLimited { .. } => "rate_limited",
            Self::NetworkFailure => "network_failure",
            Self::OtherFailure => "other_failure",
            Self::AuthFailure => "auth_failure",
        }
    }
}

/// 单个账号的调度状态。可序列化保存到本机私有文件。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountSchedule {
    pub generation: u64,
    pub refresh_seconds: u32,
    pub next_attempt_unix: Option<i64>,
    pub failures: u32,
    pub paused_until_reauth: bool,
    pub last_attempt_unix: Option<i64>,
    pub last_success_unix: Option<i64>,
    pub last_outcome: Option<AttemptOutcome>,
}

impl AccountSchedule {
    /// 新授权账号立即到期一次。
    pub fn new(generation: u64, refresh_seconds: u32, now: i64) -> Self {
        Self {
            generation,
            refresh_seconds: refresh_seconds.max(1),
            next_attempt_unix: Some(now),
            failures: 0,
            paused_until_reauth: false,
            last_attempt_unix: None,
            last_success_unix: None,
            last_outcome: None,
        }
    }

    /// 本地保存的调度字段是否合理。调度按账号独立，不绑定授权代次。
    pub fn is_valid(&self) -> bool {
        self.refresh_seconds > 0
            && self.failures <= MAX_FAILURES
            && self.next_attempt_unix.is_none_or(|value| value >= 0)
            && self.last_attempt_unix.is_none_or(|value| value >= 0)
            && self.last_success_unix.is_none_or(|value| value >= 0)
    }

    /// 是否到达允许尝试的时间。暂停或撤销后不会到期。
    pub fn is_due(&self, now: i64) -> bool {
        !self.paused_until_reauth && self.next_attempt_unix.is_some_and(|next| now >= next)
    }

    /// 距下一次尝试的等待秒数；已到期返回 0，暂停或撤销返回 None。
    pub fn wait_seconds(&self, now: i64) -> Option<i64> {
        if self.paused_until_reauth {
            return None;
        }
        self.next_attempt_unix
            .map(|next| next.saturating_sub(now).max(0))
    }

    /// 重新授权：刷新代次并解除认证暂停；不绕过尚未到期的 429 等待。
    pub fn authorize(&mut self, generation: u64, now: i64) {
        self.generation = generation;
        self.paused_until_reauth = false;
        let rate_limited = matches!(self.last_outcome, Some(AttemptOutcome::RateLimited { .. }))
            && self.next_attempt_unix.is_some_and(|next| next > now);
        if !rate_limited {
            self.failures = 0;
            self.next_attempt_unix = Some(now);
            self.last_outcome = None;
        }
    }

    /// 配置刷新间隔变化后，成功状态的下一尝试时间按新间隔重新计算。
    pub fn set_refresh_seconds(&mut self, refresh_seconds: u32) {
        let next = refresh_seconds.max(1);
        if self.refresh_seconds == next {
            return;
        }
        self.refresh_seconds = next;
        if matches!(self.last_outcome, Some(AttemptOutcome::Success))
            && let Some(last_success) = self.last_success_unix
        {
            self.next_attempt_unix = Some(last_success.saturating_add(i64::from(next)));
        }
    }

    /// 撤销授权：停止后续调度，保留最后成功时间。
    pub fn revoke(&mut self) {
        self.next_attempt_unix = None;
        self.paused_until_reauth = false;
        self.failures = 0;
        self.last_outcome = None;
    }

    /// 记录一次尝试结果并计算下一次允许时间。`jitter` 由调用方注入，范围由本函数约束。
    pub fn record(&mut self, now: i64, outcome: AttemptOutcome, jitter: u64) {
        self.last_attempt_unix = Some(now);
        self.last_outcome = Some(outcome);
        match outcome {
            AttemptOutcome::Success => {
                self.failures = 0;
                self.paused_until_reauth = false;
                self.last_success_unix = Some(now);
                self.next_attempt_unix = Some(now.saturating_add(i64::from(self.refresh_seconds)));
            }
            AttemptOutcome::RateLimited {
                retry_after_seconds: Some(seconds),
            } => {
                self.failures = self.failures.saturating_add(1).min(MAX_FAILURES);
                self.paused_until_reauth = false;
                let delay = i64::try_from(seconds)
                    .unwrap_or(MAX_RATE_LIMIT_SECONDS)
                    .clamp(0, MAX_RATE_LIMIT_SECONDS);
                self.next_attempt_unix = Some(now.saturating_add(delay));
            }
            AttemptOutcome::RateLimited {
                retry_after_seconds: None,
            } => {
                self.failures = self.failures.saturating_add(1).min(MAX_FAILURES);
                self.paused_until_reauth = false;
                let delay = backoff_delay(self.refresh_seconds, self.failures, jitter);
                self.next_attempt_unix = Some(now.saturating_add(delay));
            }
            AttemptOutcome::NetworkFailure | AttemptOutcome::OtherFailure => {
                self.failures = self.failures.saturating_add(1).min(MAX_FAILURES);
                self.paused_until_reauth = false;
                let delay = backoff_delay(self.refresh_seconds, self.failures, jitter);
                self.next_attempt_unix = Some(now.saturating_add(delay));
            }
            AttemptOutcome::AuthFailure => {
                self.failures = self.failures.saturating_add(1).min(MAX_FAILURES);
                self.paused_until_reauth = true;
                self.next_attempt_unix = None;
            }
        }
    }

    /// 手动刷新只受尚未到期的 429 等待限制；普通成功间隔与退避不阻止手动操作。
    pub fn manual_rate_limit_wait(&self, now: i64) -> Option<i64> {
        if matches!(self.last_outcome, Some(AttemptOutcome::RateLimited { .. })) {
            self.next_attempt_unix
                .filter(|next| *next > now)
                .map(|next| next.saturating_sub(now))
        } else {
            None
        }
    }

    /// 无数据可读（如 Claude 尚未桥接样本）时按正常间隔再试，不累计失败退避。
    pub fn record_retry_later(&mut self, now: i64) {
        self.last_attempt_unix = Some(now);
        self.last_outcome = Some(AttemptOutcome::OtherFailure);
        self.next_attempt_unix = Some(now.saturating_add(i64::from(self.refresh_seconds)));
    }
}

/// 从配置刷新间隔开始指数退避并加有界抖动，总等待不超过 [`MAX_BACKOFF_SECONDS`]。
pub fn backoff_delay(base_seconds: u32, failures: u32, jitter: u64) -> i64 {
    let exponent = failures.saturating_sub(1).min(16);
    let base = i64::from(base_seconds.max(1))
        .saturating_mul(1i64 << exponent)
        .min(MAX_BACKOFF_SECONDS);
    let bound = (base / 4) as u64;
    let jitter = jitter % (bound + 1);
    base.saturating_add(jitter as i64).min(MAX_BACKOFF_SECONDS)
}

/// 注入时钟抽象。
pub trait Clock {
    fn now_unix(&self) -> i64;
}

/// 固定时钟，用于模拟测试。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedClock(pub i64);

impl Clock for FixedClock {
    fn now_unix(&self) -> i64 {
        self.0
    }
}

/// 系统时钟。
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0)
    }
}

/// 多账号调度器：按账号独立保存状态，慢账号不改变其他账号的到期时间。
#[derive(Debug, Clone)]
pub struct Scheduler {
    refresh_seconds: u32,
    accounts: BTreeMap<u64, AccountSchedule>,
}

impl Scheduler {
    pub fn new(refresh_seconds: u32) -> Self {
        Self {
            refresh_seconds: refresh_seconds.max(1),
            accounts: BTreeMap::new(),
        }
    }

    /// 加入或重新授权一个账号。代次变化时重置退避并立即到期。
    pub fn authorize(&mut self, account_id: u64, generation: u64, now: i64) {
        match self.accounts.get_mut(&account_id) {
            Some(schedule) => schedule.authorize(generation, now),
            None => {
                self.accounts.insert(
                    account_id,
                    AccountSchedule::new(generation, self.refresh_seconds, now),
                );
            }
        }
    }

    pub fn revoke(&mut self, account_id: u64) {
        if let Some(schedule) = self.accounts.get_mut(&account_id) {
            schedule.revoke();
        }
    }

    pub fn schedule(&self, account_id: u64) -> Option<&AccountSchedule> {
        self.accounts.get(&account_id)
    }

    /// 到期账号按稳定 ID 升序返回。
    pub fn due(&self, now: i64) -> Vec<u64> {
        self.accounts
            .iter()
            .filter(|(_, schedule)| schedule.is_due(now))
            .map(|(id, _)| *id)
            .collect()
    }

    /// 下一个到期时刻；暂停与撤销的账号不参与唤醒。
    pub fn next_wake_unix(&self, now: i64) -> Option<i64> {
        self.accounts
            .values()
            .filter(|schedule| !schedule.paused_until_reauth)
            .filter_map(|schedule| schedule.next_attempt_unix)
            .map(|next| next.max(now))
            .min()
    }

    /// 记录指定账号的结果；未知账号返回 false。
    pub fn record(
        &mut self,
        account_id: u64,
        now: i64,
        outcome: AttemptOutcome,
        jitter: u64,
    ) -> bool {
        match self.accounts.get_mut(&account_id) {
            Some(schedule) => {
                schedule.record(now, outcome, jitter);
                true
            }
            None => false,
        }
    }
}
