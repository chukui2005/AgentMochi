mod queue;
#[cfg(test)]
mod tests;
mod view;

use super::*;
use crate::services::{SpriteJob as Job, Sprites};
use agentmochi_core::sprites::{Links, Pack, Problem, store::State};
use std::{
    collections::BTreeSet,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(super) struct Form {
    jobs: queue::Queue,
    links: Links,
    now: i64,
    private: bool,
    selecting: bool,
    chosen: BTreeSet<Pack>,
    confirm: Option<Pack>,
    confirm_close: bool,
    force_close: bool,
    // Inline offer is tied to the user's last successful test, never to a
    // passive scan. Wait for the tray's validated panel if it arrives later.
    offer: Option<(Pack, i64)>,
    invalid_until: [i64; 8],
    inline: Option<Pack>,
}

fn mib(n: u64) -> String {
    format!("{:.2} MiB", n as f64 / 1_048_576.)
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

impl Form {
    pub fn open(&mut self, service: Sprites) {
        self.jobs.service = Some(service);
        self.jobs.scan(false);
    }
    pub fn refresh(&mut self) {
        if self.jobs.progress().is_none() {
            self.jobs.last_install = None;
        }
        self.jobs.scan(true);
    }
    pub fn update_links(&mut self, mut links: Links) {
        // A revoked or rejected connection cannot be restored by a delayed
        // copy of the same panel. Other live accounts still qualify.
        for (i, link) in links.0.iter_mut().enumerate() {
            let old = self.links.0[i];
            if old.monitored_until > self.now
                && link.monitored_until == 0
                && !old.multiple
                && old.until == link.until
                && link.configured
            {
                self.invalid_until[i] = old.until;
            }
            if self.invalid_until[i] >= link.until && !link.multiple {
                link.until = 0;
                link.monitored_until = 0;
            }
        }
        self.links = links;
    }
    pub fn invalidate(&mut self, provider: Provider) {
        self.hide_offer();
        let Some(p) = Pack::for_provider(provider) else {
            return;
        };
        let index = p as usize;
        let link = &mut self.links.0[index];
        if !link.multiple {
            self.invalid_until[index] = self.invalid_until[index].max(link.until);
            link.until = 0;
            link.monitored_until = 0;
        }
    }
    pub fn cancel(&self) {
        self.jobs.cancel();
    }
    pub fn finish(&mut self) {
        self.jobs.finish();
    }
    pub fn transferring(&self) -> bool {
        self.jobs.progress().is_some() || self.jobs.writing()
    }
    pub fn local_available(&self) -> bool {
        !self.jobs.busy() && !self.selecting && self.confirm.is_none()
    }
    pub fn apply_local(&mut self, provider: Provider, edit: skin_menu::LocalSkin) {
        self.jobs
            .write_local(provider, move || skin_menu::apply(provider, edit));
    }
    pub fn allow_close(&mut self) -> bool {
        if self.force_close || self.jobs.progress().is_none_or(|p| p.stopping) {
            return true;
        }
        self.confirm_close = true;
        false
    }
    fn close_choice(&mut self, abort: bool) -> Option<Command> {
        self.confirm_close = false;
        if abort {
            self.force_close = true;
            self.cancel();
            Some(Command::Close)
        } else {
            None
        }
    }

    fn privacy(&mut self, private: bool) {
        if private && !self.private {
            self.end_selection();
            self.offer = None;
            self.inline = None;
        }
        self.private = private;
    }
    pub fn poll(&mut self, ui: &Ui, private: bool) {
        self.privacy(private);
        self.now = now();
        self.jobs.poll();
        if self.jobs.progress().is_none() {
            self.confirm_close = false;
        }
        if self.jobs.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(90));
        }
        if !self.private {
            if let Some(until) = self
                .links
                .0
                .iter()
                .flat_map(|s| [s.until, s.monitored_until])
                .filter(|t| *t > self.now)
                .min()
            {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs((until - self.now) as u64));
            }
            self.check_offer();
        }
    }
    fn recommended(&self, p: Pack) -> bool {
        let local = self.jobs.local[p as usize];
        !self.private
            && self.links.active(p, self.now)
            && self.jobs.ready
            && !local.custom
            && !local.ignored
            && local.state == State::Missing
            && !self.jobs.queued(p)
            && self.jobs.installable(p)
    }
    pub fn count(&self) -> usize {
        Pack::ALL
            .into_iter()
            .filter(|&p| self.recommended(p))
            .count()
    }
    pub fn connected(&mut self, provider: Provider) {
        if !self.private {
            self.offer = Pack::for_provider(provider).map(|p| {
                self.invalid_until[p as usize] = 0;
                (p, self.now + 30)
            });
            self.inline = None;
            self.check_offer();
        }
    }
    pub fn hide_offer(&mut self) {
        self.offer = None;
        self.inline = None;
    }
    fn check_offer(&mut self) {
        if let Some(p) = self.inline
            && (!self.links.active(p, self.now)
                || self.jobs.local[p as usize].ignored
                || self.jobs.local[p as usize].custom)
        {
            self.inline = None;
        }
        let Some((p, expires)) = self.offer else {
            return;
        };
        if self.now >= expires {
            self.offer = None;
            return;
        }
        if self.jobs.busy() || !self.jobs.ready || !self.links.active(p, self.now) {
            return;
        }
        self.offer = None;
        if self.recommended(p)
            && !self.jobs.local[p as usize].seen
            && self.jobs.submit(Job::Seen, [p])
        {
            self.inline = Some(p);
        }
    }

    fn end_selection(&mut self) {
        self.selecting = false;
        self.chosen.clear();
    }
    fn begin_selection(&mut self, matches_only: bool) {
        self.confirm = None;
        self.selecting = true;
        self.chosen.clear();
        if matches_only {
            // Explicitly selecting recommendations never initiates a transfer.
            self.pick(true);
        }
    }
    fn available(&self) -> impl Iterator<Item = Pack> + '_ {
        Pack::ALL.into_iter().filter(|&p| self.jobs.installable(p))
    }
    fn selected(&self) -> Vec<Pack> {
        self.available()
            .filter(|p| self.chosen.contains(p))
            .collect()
    }
    fn pick(&mut self, recommended: bool) {
        self.chosen = self
            .available()
            .filter(|&p| !recommended || self.recommended(p))
            .collect();
    }
    fn install_selected(&mut self) -> bool {
        if self.jobs.submit(Job::Install, self.selected()) {
            self.end_selection();
            true
        } else {
            false
        }
    }
    fn can_connect(&self, p: Pack) -> bool {
        !self.private
            && match p {
                Pack::Claude | Pack::ChatGpt | Pack::Kimi | Pack::DeepSeek => {
                    self.links.0[p as usize].monitored_until <= self.now
                }
                _ => false,
            }
    }
    fn usage(&self, p: Pack, en: bool) -> &'static str {
        let t = |zh, eng| if en { eng } else { zh };
        let link = self.links.0[p as usize];
        match p {
            Pack::Gemini | Pack::Doubao | Pack::Qwen => t("仅供预览", "Preview only"),
            Pack::Grok => t("Cursor · 暂无自动采集", "Cursor · Preview only"),
            _ if self.private => t("可用于预警与预览", "Alerts and preview"),
            _ if !link.configured => t("未连接，可预览", "Not connected"),
            _ if !self.links.active(p, self.now) => t("等待读数", "Waiting for readings"),
            _ if link.monitored_until <= self.now => t("未开启监控", "Monitoring off"),
            _ => t("已开启监控", "Monitoring on"),
        }
    }
    fn description(&self, p: Pack, en: bool) -> String {
        let t = |zh, eng| if en { eng } else { zh };
        if let Some(progress) = self.jobs.progress()
            && progress.pack == p
        {
            if progress.stopping {
                return t("正在取消…", "Cancelling…").into();
            }
            if progress.bytes >= p.info().bytes {
                return t("正在校验动画…", "Verifying animation…").into();
            }
            return format!(
                "{}  {} / {}",
                t("下载中", "Downloading"),
                mib(progress.bytes),
                mib(p.info().bytes)
            );
        }
        if self.jobs.queued(p) {
            return t("等待下载", "Queued").into();
        }
        let status = self.usage(p, en);
        match p {
            Pack::Claude => format!("Claude Code · {status}"),
            Pack::ChatGpt => format!("Codex · {status}"),
            Pack::Kimi => format!("{} · {status}", t("月之暗面 API", "Moonshot API")),
            Pack::DeepSeek => format!("DeepSeek API · {status}"),
            _ => status.into(),
        }
    }
}

fn problem(issue: Problem, en: bool) -> String {
    let t = |zh, eng| if en { eng } else { zh };
    match issue {
        Problem::Network => t(
            "网络中断，请检查网络后重试。",
            "Connection failed. Check your network and retry.",
        ),
        Problem::Location => t(
            "下载地址不受信任，已停止。",
            "Untrusted download address. Transfer stopped.",
        ),
        Problem::NotFound => t(
            "此版本的资源暂不可用。",
            "This asset is unavailable for this version.",
        ),
        Problem::Invalid => t(
            "文件校验失败，原文件已保留。",
            "Verification failed. Original files kept.",
        ),
        Problem::Storage => t(
            "无法读写，请检查文件占用或目录权限。",
            "Check file access and folder permissions.",
        ),
        Problem::Space(0) => t(
            "磁盘空间不足，请释放空间后重试。",
            "Disk full. Free some space and retry.",
        ),
        Problem::Space(n) => {
            return if en {
                format!("Free another {} and retry.", mib(n))
            } else {
                format!("还需释放 {}，请清理后重试。", mib(n))
            };
        }
        Problem::Busy => t(
            "目录正在使用中，请稍后重试。",
            "Another installation is active. Retry later.",
        ),
        Problem::Cancelled => t("已取消", "Cancelled"),
    }
    .into()
}
