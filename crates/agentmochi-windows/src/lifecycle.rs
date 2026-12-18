//! 托盘图标生命周期状态机，与 Win32 解耦，便于离线测试重复通知与有限重试。

/// 添加或重建图标后的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnsureOutcome {
    Visible,
    Updated,
    RetryPending,
    Failed,
    Noop,
}

#[derive(Debug, Clone, Copy)]
pub struct TrayLifecycle {
    max_attempts: u32,
    attempts: u32,
    visible: bool,
    retry_pending: bool,
    failed: bool,
}

impl TrayLifecycle {
    pub fn new(max_attempts: u32) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            attempts: 0,
            visible: false,
            retry_pending: false,
            failed: false,
        }
    }

    #[cfg(test)]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    #[cfg(test)]
    pub fn is_retry_pending(&self) -> bool {
        self.retry_pending
    }

    #[cfg(test)]
    pub fn is_failed(&self) -> bool {
        self.failed
    }

    #[cfg(test)]
    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    /// 首次添加。重复调用在已可见时不会再次调用底层添加。
    pub fn start(&mut self, add: impl FnOnce() -> bool) -> EnsureOutcome {
        if self.visible {
            return EnsureOutcome::Visible;
        }
        self.attempts = 0;
        self.retry_pending = false;
        self.failed = false;
        self.try_add(add)
    }

    /// 定时器重试；没有待重试状态时幂等返回。
    pub fn retry(&mut self, add: impl FnOnce() -> bool) -> EnsureOutcome {
        if !self.retry_pending {
            return if self.visible {
                EnsureOutcome::Visible
            } else if self.failed {
                EnsureOutcome::Failed
            } else {
                EnsureOutcome::Noop
            };
        }
        self.try_add(add)
    }

    /// Explorer 重建通知。先尝试 NIM_MODIFY 更新已有图标；图标已丢失时再 NIM_ADD。
    /// 重复广播且图标仍在时只更新，不重复添加。
    pub fn on_taskbar_created(
        &mut self,
        modify: impl FnOnce() -> bool,
        add: impl FnOnce() -> bool,
    ) -> EnsureOutcome {
        if self.failed {
            return EnsureOutcome::Failed;
        }
        if self.visible && modify() {
            return EnsureOutcome::Updated;
        }
        let fresh = self.visible || !self.retry_pending;
        self.visible = false;
        self.retry_pending = false;
        if fresh {
            self.attempts = 0;
        }
        self.try_add(add)
    }

    /// 退出清理；重复调用不会重复通知 Shell 删除。
    pub fn remove(&mut self, remove: impl FnOnce() -> bool) -> bool {
        let was_visible = self.visible;
        self.visible = false;
        self.retry_pending = false;
        if was_visible {
            let _ = remove();
        }
        was_visible
    }

    fn try_add(&mut self, add: impl FnOnce() -> bool) -> EnsureOutcome {
        if self.visible {
            return EnsureOutcome::Visible;
        }
        if self.failed {
            return EnsureOutcome::Failed;
        }
        self.attempts = self.attempts.saturating_add(1);
        if add() {
            self.visible = true;
            self.retry_pending = false;
            self.attempts = 0;
            EnsureOutcome::Visible
        } else if self.attempts >= self.max_attempts {
            self.failed = true;
            self.retry_pending = false;
            EnsureOutcome::Failed
        } else {
            self.retry_pending = true;
            EnsureOutcome::RetryPending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn lifecycle_adds_once_and_removes_once() {
        let mut lifecycle = TrayLifecycle::new(3);
        let mut adds = 0;
        assert_eq!(
            lifecycle.start(|| {
                adds += 1;
                true
            }),
            EnsureOutcome::Visible
        );
        assert!(lifecycle.is_visible());
        assert_eq!(adds, 1);

        // 重复启动通知幂等。
        assert_eq!(
            lifecycle.start(|| {
                adds += 1;
                true
            }),
            EnsureOutcome::Visible
        );
        assert_eq!(adds, 1);
        assert_eq!(lifecycle.retry(|| unreachable!()), EnsureOutcome::Visible);

        let mut removes = 0;
        assert!(lifecycle.remove(|| {
            removes += 1;
            true
        }));
        assert_eq!(removes, 1);
        assert!(!lifecycle.is_visible());
        // 退出清理重复调用幂等。
        assert!(!lifecycle.remove(|| {
            removes += 1;
            true
        }));
        assert_eq!(removes, 1);
    }

    #[test]
    fn shell_not_ready_retries_with_finite_budget_then_fails() {
        let mut lifecycle = TrayLifecycle::new(3);
        let attempts = Cell::new(0);
        let fail = || {
            attempts.set(attempts.get() + 1);
            false
        };
        assert_eq!(lifecycle.start(fail), EnsureOutcome::RetryPending);
        assert!(lifecycle.is_retry_pending());
        assert_eq!(lifecycle.attempts(), 1);
        assert_eq!(lifecycle.retry(fail), EnsureOutcome::RetryPending);
        assert_eq!(lifecycle.attempts(), 2);
        assert_eq!(lifecycle.retry(fail), EnsureOutcome::Failed);
        assert!(lifecycle.is_failed());
        assert!(!lifecycle.is_retry_pending());
        assert_eq!(lifecycle.attempts(), 3);
        assert_eq!(attempts.get(), 3);
        // 失败后不再无限重试。
        assert_eq!(lifecycle.retry(fail), EnsureOutcome::Failed);
        assert_eq!(attempts.get(), 3);
        assert!(!lifecycle.remove(|| {
            attempts.set(attempts.get() + 1);
            true
        }));
        assert_eq!(attempts.get(), 3);
    }

    #[test]
    fn retry_can_succeed_after_shell_becomes_ready() {
        let mut lifecycle = TrayLifecycle::new(5);
        assert_eq!(lifecycle.start(|| false), EnsureOutcome::RetryPending);
        assert_eq!(lifecycle.retry(|| true), EnsureOutcome::Visible);
        assert!(lifecycle.is_visible());
        assert!(!lifecycle.is_retry_pending());
        assert_eq!(lifecycle.attempts(), 0);
        assert_eq!(lifecycle.retry(|| unreachable!()), EnsureOutcome::Visible);
    }

    #[test]
    fn taskbar_created_is_idempotent_and_recovers_after_explorer_restart() {
        let mut lifecycle = TrayLifecycle::new(3);
        assert_eq!(lifecycle.start(|| true), EnsureOutcome::Visible);

        // 图标仍在：只 NIM_MODIFY，不重复 NIM_ADD。
        let mut adds = 0;
        let mut modifies = 0;
        for _ in 0..2 {
            assert_eq!(
                lifecycle.on_taskbar_created(
                    || {
                        modifies += 1;
                        true
                    },
                    || {
                        adds += 1;
                        true
                    }
                ),
                EnsureOutcome::Updated
            );
        }
        assert_eq!(modifies, 2);
        assert_eq!(adds, 0);

        // Explorer 重启后旧图标消失：NIM_MODIFY 失败，重新 NIM_ADD。
        assert_eq!(
            lifecycle.on_taskbar_created(
                || false,
                || {
                    adds += 1;
                    true
                }
            ),
            EnsureOutcome::Visible
        );
        assert_eq!(adds, 1);
        assert!(lifecycle.is_visible());
    }

    #[test]
    fn taskbar_created_retries_when_shell_not_ready_and_budget_is_finite() {
        let mut lifecycle = TrayLifecycle::new(2);
        assert_eq!(lifecycle.start(|| true), EnsureOutcome::Visible);
        // 模拟 Explorer 重启后 Shell 仍未就绪。
        let mut attempts = 0;
        let mut add = || {
            attempts += 1;
            false
        };
        assert_eq!(
            lifecycle.on_taskbar_created(|| false, &mut add),
            EnsureOutcome::RetryPending
        );
        // 重复广播不应重置正在进行的重试预算。
        assert_eq!(
            lifecycle.on_taskbar_created(|| false, &mut add),
            EnsureOutcome::Failed
        );
        assert_eq!(attempts, 2);
        assert!(lifecycle.is_failed());
    }
}
