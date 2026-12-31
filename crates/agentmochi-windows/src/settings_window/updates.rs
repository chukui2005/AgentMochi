use super::*;
use crate::services::Updates;
use agentmochi_core::update::{Artifact, CURRENT, Info, Issue, Job, Result};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
};

struct Pending {
    result: Receiver<Result<Info>>,
    stop: Arc<AtomicBool>,
    action: Job,
}
#[derive(Default)]
pub(super) struct Form {
    pub service: Option<Updates>,
    pub info: Info,
    pending: Option<Pending>,
    error: Option<Issue>,
    refresh: Option<std::time::Instant>,
}
fn hint(u: &mut Ui, text: impl Into<String>) {
    u.add(Label::new(RichText::new(text.into()).size(13.).color(SUB)).wrap());
}
impl Form {
    pub fn open(&mut self) {
        if self.pending.is_none() {
            self.start(Job::View);
        }
    }
    fn start(&mut self, action: Job) {
        if self.pending.is_some() {
            return;
        }
        let Some(service) = self.service.clone() else {
            return;
        };
        let (tx, result) = sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let job = action.clone();
        if !matches!(action, Job::View) {
            self.error = None;
        }
        if std::thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                let _ = tx.send(service(job, cancel));
            })
            .is_ok()
        {
            self.pending = Some(Pending {
                result,
                stop,
                action,
            });
        } else {
            self.error = Some(Issue::Storage);
        }
    }
    pub fn cancel(&self) {
        if let Some(active) = &self.pending
            && matches!(
                active.action,
                Job::Check | Job::Prepare { .. } | Job::Download { .. }
            )
        {
            active.stop.store(true, Ordering::Release);
        }
    }
    pub fn finish(&mut self) {
        self.cancel();
        if let Some(active) = self.pending.take() {
            let _ = active.result.recv();
        }
    }
    pub fn poll(&mut self, u: &Ui) {
        let Some(active) = &self.pending else {
            // Refresh the tray's work without starting another network request.
            if let Some(at) = self.refresh {
                let left = at.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    self.refresh = None;
                    self.open();
                    u.ctx().request_repaint();
                } else {
                    u.ctx().request_repaint_after(left);
                }
            }
            return;
        };
        match active.result.try_recv() {
            Err(TryRecvError::Empty) => u
                .ctx()
                .request_repaint_after(std::time::Duration::from_millis(125)),
            result => {
                let job = self.pending.take().unwrap().action;
                self.complete(job, result.unwrap_or(Err(Issue::Storage)));
                u.ctx().request_repaint();
            }
        }
    }
    fn complete(&mut self, job: Job, result: Result<Info>) {
        match result {
            Ok(mut info) => {
                if info.latest == self.info.latest
                    && info.downloaded.is_none()
                    && self
                        .info
                        .downloaded
                        .as_ref()
                        .is_some_and(|d| !self.info.managed || d.kind == Artifact::Portable)
                {
                    info.downloaded = self.info.downloaded.take();
                }
                let prepare = matches!(job, Job::Check | Job::SetAutomatic(true))
                    && info.should_prepare()
                    && info.package_error.is_none();
                if info.offer_install() && self.error != Some(Issue::Installer) {
                    self.error = None;
                }
                self.info = info;
                if prepare && let Some(version) = self.info.latest.clone() {
                    self.start(Job::Prepare { version });
                }
            }
            Err(Issue::Cancelled) => {}
            Err(e) if matches!(job, Job::View) => {
                self.info.downloaded = None;
                self.info.preparing = e == Issue::Busy;
                self.error = Some(e);
            }
            Err(e) if matches!(job, Job::Check) => self.info.check_error = Some(e),
            Err(Issue::Busy) if matches!(job, Job::Prepare { .. } | Job::Download { .. }) => {
                self.info.preparing = true;
            }
            Err(e)
                if matches!(
                    job,
                    Job::Install { .. } | Job::Prepare { .. } | Job::Download { .. }
                ) =>
            {
                if !matches!(e, Issue::Installer | Issue::Busy) {
                    self.info.downloaded = None;
                }
                self.error = Some(e);
            }
            Err(e) => self.error = Some(e),
        }
        self.refresh = if self.info.preparing {
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1))
        } else if self.info.managed && self.info.automatic && !self.info.offer_install() {
            Some(std::time::Instant::now() + std::time::Duration::from_secs(15))
        } else {
            None
        };
    }
}

fn feedback(issue: Issue, en: bool, now: i64) -> String {
    let Some(at) = issue.retry_at(now) else {
        return issue.label(en).into();
    };
    if at <= now {
        return if en {
            "You can retry now."
        } else {
            "限流等待时间已过，可以重试。"
        }
        .into();
    }
    let local = agentmochi_ui::time_with_seconds(at);
    match (issue, en) {
        (Issue::FallbackUnavailable(_), true) => format!(
            "GitHub API limited until {local}. Select “Check for updates” to retry via Releases."
        ),
        (Issue::FallbackUnavailable(_), false) => {
            format!("GitHub 限流至 {local}。点击「检查更新」可重试备用通道。")
        }
        (_, true) => format!("GitHub rate limit reached. Retry after {local}."),
        (_, false) => format!("GitHub 已限流，请在 {local} 后重试。"),
    }
}

pub(super) fn open_folder(state: &RefCell<Draft>, open: impl FnOnce(&Path) -> bool) {
    // ShellExecuteW may dispatch WM_PAINT before returning. Release the
    // draft borrow before calling it, including on the error path.
    let file = state.borrow().updates.info.downloaded.clone();
    let Some(dir) = file.as_ref().and_then(|d| d.path.parent()) else {
        return;
    };
    let opened = open(dir);
    let mut draft = state.borrow_mut();
    if !opened {
        draft.updates.error = Some(Issue::Folder);
    } else if draft.updates.error == Some(Issue::Folder) {
        draft.updates.error = None;
    }
}

pub(super) fn shell_open(hwnd: HWND, dir: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let empty = std::ptr::null();
    let result = unsafe {
        ShellExecuteW(
            hwnd,
            crate::wide("open").as_ptr(),
            path.as_ptr(),
            empty,
            empty,
            SW_SHOWNORMAL,
        )
    };
    result as isize > 32
}

impl Form {
    pub fn installing(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| matches!(p.action, Job::Install { .. }))
    }

    pub fn draw(
        &mut self,
        ui: &mut Ui,
        en: bool,
        transferring: bool,
        unsaved: bool,
    ) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let mut job = None;
        let mut action = None;
        let busy = self.pending.is_some();
        let ready = self.info.offer_install();
        let now = agentmochi_ui::now();
        let wait_until = self
            .info
            .check_error
            .and_then(|issue| issue.wait_until(now));
        // If only the API is limited, another explicit check can retry Releases.
        let retry_blocked =
            wait_until.is_some() && matches!(self.info.check_error, Some(Issue::RateLimited(_)));
        if let Some(at) = wait_until {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs((at - now) as u64));
        }
        let mut automatic = self.info.automatic;
        body(ui, "updates", |u| {
            group(u, |u| {
                u.horizontal(|u| {
                    u.set_height(ROW);
                    u.label(RichText::new(format!("AgentMochi   v{CURRENT}")).size(18.));
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        hint(u, t("正式版  ·  Windows x64", "Stable  ·  Windows x64"));
                    });
                });
                let status = if let Some(work) = &self.pending {
                    match work.action {
                        Job::Check => t("正在获取并验证发布清单…", "Checking the signed release…"),
                        Job::Install { .. } => t(
                            "正在复核安装包并等待安装器就绪…",
                            "Verifying the installer and preparing to restart…",
                        ),
                        Job::Prepare { .. } | Job::Download { .. } => {
                            t("正在下载并校验文件…", "Downloading and verifying…")
                        }
                        _ => t("正在读取设置…", "Reading preferences…"),
                    }
                } else if self.info.preparing {
                    t(
                        "正在后台下载并校验更新…",
                        "Downloading and verifying in the background…",
                    )
                } else if let Some(issue) = self.info.check_error {
                    &feedback(issue, en, now)
                } else if self.info.incomplete {
                    t(
                        "自动检查未完成，可手动重试。",
                        "Automatic check incomplete. You can check manually.",
                    )
                } else if ready {
                    t("更新已就绪", "Update ready")
                } else if self.info.newer() {
                    t("发现新版本", "Update available")
                } else if self.info.latest.is_some() {
                    t("当前已是最新版本", "Up to date")
                } else {
                    t("尚未检查更新。", "No verified update check yet.")
                };
                u.label(status);
                if let Some(when) = self.info.checked {
                    hint(
                        u,
                        format!(
                            "{}   {}",
                            t("上次验证", "Last verified"),
                            agentmochi_ui::time(when)
                        ),
                    );
                }
                u.add_enabled_ui(!busy, |u| {
                    toggle(
                        u,
                        if self.info.managed {
                            t("自动下载更新", "Download updates automatically")
                        } else {
                            t("自动检查更新", "Check for updates automatically")
                        },
                        &mut automatic,
                    )
                });
                if automatic != self.info.automatic {
                    job = Some(Job::SetAutomatic(automatic));
                }
                let explanation = if self.info.managed {
                    t(
                        "开启后每天检查一次，在后台下载并校验。仅在你点击重启时安装。",
                        "Checks daily and downloads in the background. Only installs when you choose to restart.",
                    )
                } else {
                    t(
                        "开启后每天检查一次。便携版需手动下载和解压。",
                        "Checks daily when enabled. Download and extract portable updates manually.",
                    )
                };
                hint(u, explanation);
            });
            if let Some(version) = &self.info.latest {
                group(u, |u| {
                    u.label(format!(
                        "v{version}   ·   {}",
                        if ready {
                            t("安装包已校验", "Installer verified")
                        } else {
                            t("发布清单已验证", "Signed manifest verified")
                        }
                    ));
                    u.add_space(4.);
                    if ready {
                        let restart = !busy && !transferring && !unsaved;
                        if transferring {
                            hint(
                                u,
                                t(
                                    "请等待精灵操作完成后再重启。",
                                    "Wait for sprite tasks to finish before restarting.",
                                ),
                            );
                        } else if unsaved {
                            hint(
                                u,
                                t(
                                    "有未保存的设置。请先保存，再重启更新。",
                                    "Save your settings before restarting.",
                                ),
                            );
                        } else {
                            hint(
                                u,
                                t(
                                    "重启后保留账号和设置。也可以稍后再更新。",
                                    "Your accounts and settings will be kept. You can also update later.",
                                ),
                            );
                        }
                        u.horizontal_wrapped(|u| {
                            if u.add_enabled_ui(restart, |u| {
                                primary(u, t("重启并更新", "Restart and update")).clicked()
                            })
                            .inner
                            {
                                job = Some(Job::Install {
                                    version: version.clone(),
                                });
                            }
                            if unsaved
                                && u.add_enabled(!busy, Button::new(t("保存设置", "Save settings")))
                                    .clicked()
                            {
                                action = Some(Command::Save);
                            }
                            if self.error == Some(Issue::Installer)
                                && u.add_enabled(!busy, Button::new(t("打开目录", "Open folder")))
                                    .clicked()
                            {
                                action = Some(Command::UpdateFolder);
                            }
                        });
                    } else if self.info.preparing {
                        hint(
                            u,
                            t(
                                "校验通过后即可重启更新。",
                                "Restart will be available after verification.",
                            ),
                        );
                    } else {
                        let managed_upgrade = self.info.managed && self.info.newer();
                        if let Some(issue) = self.info.package_error {
                            hint(
                                u,
                                if issue == Issue::Package {
                                    t(
                                        "安装包已损坏，请重新下载。",
                                        "Installer damaged. Download it again.",
                                    )
                                } else {
                                    issue.label(en)
                                },
                            );
                        }
                        u.horizontal_wrapped(|u| {
                            for (kind, label, bytes) in [
                                (
                                    Artifact::Installer,
                                    if managed_upgrade {
                                        t("下载更新", "Download update")
                                    } else {
                                        t("下载安装包", "Download installer")
                                    },
                                    self.info.installer_bytes,
                                ),
                                (
                                    Artifact::Portable,
                                    t("下载便携包", "Download ZIP"),
                                    self.info.portable_bytes,
                                ),
                            ] {
                                if managed_upgrade && kind == Artifact::Portable {
                                    continue;
                                }
                                let name = format!("{label}   {:.2} MiB", bytes as f64 / 1048576.);
                                if u.add_enabled(!busy, Button::new(name)).clicked() {
                                    job = Some(Job::Download {
                                        version: version.clone(),
                                        kind,
                                    });
                                }
                            }
                        });
                        if let Some(download) = &self.info.downloaded {
                            u.add_space(6.);
                            let name = download
                                .path
                                .file_name()
                                .and_then(|v| v.to_str())
                                .unwrap_or("");
                            hint(u, format!("{}   {name}", t("校验通过", "Verified")));
                            u.horizontal_wrapped(|u| {
                                if u.add_enabled(!busy, Button::new(t("打开目录", "Open folder")))
                                    .clicked()
                                {
                                    action = Some(Command::UpdateFolder);
                                }
                                hint(
                                    u,
                                    t(
                                        "退出托盘后手动安装，便携包请解压到新目录。",
                                        "Exit the tray to install. Extract ZIPs to a new folder.",
                                    ),
                                );
                            });
                        } else if managed_upgrade {
                            hint(
                                u,
                                t(
                                    "下载完成后可在这里重启更新。",
                                    "Restart here once the update is verified.",
                                ),
                            );
                        }
                    }
                });
            } else {
                group(u, |u| {
                    u.label(t("安装与回退", "Install and roll back"));
                    hint(
                        u,
                        t(
                            "安装版升级时保留上一版。便携版请解压到独立目录，保留旧文件。",
                            "An upgrade keeps the previous installation. Extract portable builds to a separate folder.",
                        ),
                    );
                });
            }
        });
        footer(ui, |u| {
            let cancellable = self.pending.as_ref().is_some_and(|p| {
                matches!(
                    p.action,
                    Job::Check | Job::Prepare { .. } | Job::Download { .. }
                )
            });
            if cancellable {
                if u.button(t("取消", "Cancel")).clicked() {
                    self.cancel();
                }
            } else if u
                .add_enabled_ui(!busy && !retry_blocked, |u| {
                    let label = t("检查更新", "Check for updates");
                    if ready {
                        u.button(label)
                    } else {
                        primary(u, label)
                    }
                    .clicked()
                })
                .inner
            {
                job = Some(Job::Check)
            }
            if u.button(t("关闭", "Close")).clicked() {
                self.cancel();
                action = Some(Command::Close);
            }
            if let Some(error) = self.error {
                hint(u, feedback(error, en, now));
            }
        });
        if let Some(job) = job {
            self.start(job)
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::update::Download;
    use agentmochi_ui::surface::Surface;

    fn ready() -> Draft {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.page = 9;
        draft.updates.info = Info {
            managed: true,
            automatic: true,
            latest: Some("1.2.3".into()),
            checked: Some(1798906200),
            installer_bytes: 4691053,
            portable_bytes: 6103000,
            downloaded: Some(Download {
                kind: Artifact::Installer,
                path: Artifact::Installer.name("1.2.3").unwrap().into(),
            }),
            ..Default::default()
        };
        draft
    }

    #[test]
    fn check_prepares_installer_only_for_enabled_managed_upgrade() {
        for (managed, automatic, newer, expected) in [
            (true, true, true, true),
            (true, false, true, false),
            (false, true, true, false),
            (true, true, false, false),
        ] {
            let mut page = Form::default();
            let (tx, rx) = sync_channel(2);
            page.service = Some(Arc::new(move |job, _| {
                tx.send(job).unwrap();
                Err(Issue::Cancelled)
            }));
            let info = Info {
                managed,
                automatic,
                latest: Some(if newer { "99.0.0" } else { CURRENT }.into()),
                ..Default::default()
            };
            page.complete(Job::View, Ok(info.clone()));
            assert!(page.pending.is_none(), "passive reads must stay offline");
            page.complete(Job::Check, Ok(info));
            assert_eq!(page.pending.is_some(), expected);
            page.finish();
            if expected {
                assert!(
                    matches!(rx.try_recv(), Ok(Job::Prepare { version }) if version == "99.0.0")
                );
            }
            assert!(rx.try_recv().is_err(), "normal exit must not install");
        }
    }

    #[test]
    fn missing_or_invalid_cache_removes_the_ready_badge_and_allows_retry() {
        let mut page = ready().updates;
        let mut checked = page.info.clone();
        checked.downloaded = None;
        checked.package_error = Some(Issue::Package);
        page.complete(Job::View, Ok(checked));
        assert!(!page.info.offer_install());
        assert!(page.pending.is_none());
        page.complete(Job::View, Ok(ready().updates.info));
        assert!(page.info.offer_install());
        assert!(!page.installing());
        page.complete(Job::View, Err(Issue::Signature));
        assert!(!page.info.offer_install());
        assert_eq!(page.error, Some(Issue::Signature));
    }

    #[test]
    fn only_newer_installer_in_managed_copy_offers_restart() {
        let mut page = ready().updates;
        assert!(page.info.offer_install());
        page.info.managed = false;
        assert!(!page.info.offer_install());
        page.info.managed = true;
        page.info.downloaded.as_mut().unwrap().kind = Artifact::Portable;
        assert!(!page.info.offer_install());
        page.info.downloaded.as_mut().unwrap().kind = Artifact::Installer;
        page.info.latest = Some(CURRENT.into());
        assert!(!page.info.offer_install());
        let mut page = ready().updates;
        page.complete(
            Job::Install {
                version: "1.2.3".into(),
            },
            Err(Issue::Package),
        );
        assert!(!page.info.offer_install());
        assert!(page.info.downloaded.is_none());
    }

    #[test]
    fn restart_click_is_explicit_and_submits_only_once() {
        use crate::settings_window::interaction::settle;
        use agentmochi_ui::egui::{Event, PointerButton, pos2};
        let mut draft = ready();
        let (tx, rx) = sync_channel(0);
        draft.updates.service = Some(Arc::new(move |job, _| {
            tx.send(job).unwrap();
            Err(Issue::Installer)
        }));
        let mut surface = Surface::default();
        let mut click = |draft: &mut Draft, x, y, name: &str| {
            let pos = pos2(x, y);
            surface.input.events.push(Event::PointerMoved(pos));
            for press in [None, Some(true), Some(false), None] {
                if let Some(pressed) = press {
                    surface.input.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                surface.frame(824, 574, 1., |ui| {
                    background(ui);
                    assert!(draft.draw(ui).is_none());
                });
            }
            if !name.is_empty() {
                save_settings_frame(&surface, name, 824, 574);
            }
        };
        click(&mut draft, 500., 480., "updates-install");
        assert!(rx.try_recv().is_err());
        draft.warning = "15".into();
        click(&mut draft, 270., 357., "updates-unsaved");
        assert!(!draft.updates.installing());
        assert!(rx.try_recv().is_err());
        draft.warning = draft.saved_form.warning_percent.to_string();
        click(&mut draft, 270., 357., "");
        assert!(draft.updates.installing());
        assert!(
            matches!(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            Job::Install{version} if version=="1.2.3")
        );
        settle(&mut draft, &mut surface, |d| d.updates.pending.is_some());
        assert_eq!(draft.updates.error, Some(Issue::Installer));
        assert!(draft.updates.info.offer_install());
        assert!(rx.try_recv().is_err());
        draft.updates.finish();
    }

    #[test]
    fn shell_can_repaint_and_retry_without_losing_the_download() {
        let state = RefCell::new(Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        ));
        let path = Download {
            path: Path::new("updates").join("example.exe"),
            kind: Artifact::Installer,
        };
        state.borrow_mut().updates.info.downloaded = Some(path.clone());
        for ok in [false, true] {
            open_folder(&state, |dir| {
                assert_eq!(dir, Path::new("updates"));
                assert!(
                    state.try_borrow_mut().is_ok(),
                    "WM_PAINT must be able to reborrow the draft"
                );
                ok
            });
            assert_eq!(state.borrow().updates.error, (!ok).then_some(Issue::Folder));
            assert_eq!(state.borrow().updates.info.downloaded.as_ref(), Some(&path));
        }
    }

    #[test]
    fn retry_is_available_for_a_temporary_fallback_failure_only() {
        use crate::settings_window::interaction::{click, frame};
        let at = agentmochi_ui::now() + 1200;
        for (issue, enabled, language, name) in [
            (
                Issue::RateLimited(Some(at)),
                false,
                Language::ZhCn,
                "update-wait",
            ),
            (
                Issue::FallbackUnavailable(Some(at)),
                true,
                Language::ZhCn,
                "update-fallback",
            ),
            (
                Issue::FallbackUnavailable(Some(at)),
                true,
                Language::EnUs,
                "update-fallback-en",
            ),
        ] {
            let mut draft = ready();
            draft.form.language = language;
            draft.updates.info = Info {
                check_error: Some(issue),
                ..Info::default()
            };
            let (tx, rx) = sync_channel(0);
            draft.updates.service = Some(Arc::new(move |job, stop| {
                tx.send((job, stop)).unwrap();
                Ok(Info::default())
            }));
            let mut surface = Surface::default();
            frame(&mut draft, &mut surface, vec![]);
            save_settings_frame(&surface, name, 824, 574);
            click(&mut draft, &mut surface, 756., 542.);
            assert_eq!(draft.updates.pending.is_some(), enabled, "{name}");
            if enabled {
                let (job, stop) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                assert!(matches!(job, Job::Check));
                assert!(!stop.load(Ordering::Acquire));
                draft.updates.finish();
                assert!(stop.load(Ordering::Acquire));
                assert!(draft.updates.pending.is_none());
                assert_eq!(draft.updates.info.check_error, Some(issue));
            }
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn cancelling_a_manual_check_does_not_replace_the_last_result_with_an_error() {
        let mut page = Form::default();
        let previous = page.info.clone();
        page.complete(Job::Check, Err(Issue::Cancelled));
        assert_eq!(page.info, previous);
    }

    #[test]
    fn failed_check_keeps_last_verification_until_successful_retry() {
        let mut page = Form::default();
        page.info.checked = Some(10);
        let limit = Issue::RateLimited(Some(1800000012));
        page.complete(Job::Check, Err(limit));
        assert_eq!(page.info.checked, Some(10));
        assert_eq!(page.info.check_error, Some(limit));
        let saved = page.info;
        let mut page = Form::default();
        page.complete(Job::View, Ok(saved));
        assert_eq!(page.info.check_error, Some(limit));
        for en in [false, true] {
            assert!(feedback(limit, en, 1800000000).contains(":12"));
            assert!(!feedback(limit, en, 1800000012).contains(":12"));
            assert_eq!(
                feedback(Issue::RateLimited(Some(i64::MAX)), en, 100),
                Issue::RateLimited(None).label(en)
            );
        }
        page.complete(
            Job::Check,
            Ok(Info {
                checked: Some(20),
                ..Default::default()
            }),
        );
        assert_eq!(page.info.checked, Some(20));
        assert_eq!(page.info.check_error, None);
    }

    #[test]
    fn update_page_respects_privacy_and_shows_verified_download() {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.page = 9;
        draft.saved_privacy = true;
        let mut s = agentmochi_ui::surface::Surface::default();
        for n in 0..3 {
            let info = &mut draft.updates.info;
            if n != 0 {
                info.latest = Some(CURRENT.into());
                info.automatic = true;
                info.checked = Some(1_798_906_200);
                info.installer_bytes = 5197888;
                info.portable_bytes = 5824363;
            }
            if n == 2 {
                draft.form.language = Language::EnUs;
                info.downloaded = Some(Download {
                    path: Artifact::Installer.name(CURRENT).unwrap().into(),
                    kind: Artifact::Installer,
                });
            }
            for _ in 0..2 {
                s.frame(824, 574, 1., |u| {
                    background(u);
                    assert!(draft.draw(u).is_none());
                });
            }
            assert!(s.pixels.contains(&[235, 99, 37, 255]));
            save_settings_frame(
                &s,
                ["updates", "updates-ready", "updates-downloaded"][n],
                824,
                574,
            );
        }
    }
}
