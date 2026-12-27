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
}
fn hint(u: &mut Ui, text: impl Into<String>) {
    u.add(Label::new(RichText::new(text.into()).size(13.).color(SUB)).wrap());
}
impl Form {
    pub fn open(&mut self) {
        if self.pending.is_none() && self.info.downloaded.is_none() {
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
        self.error = None;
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
            && matches!(active.action, Job::Check | Job::Download { .. })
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
        let Some(active) = &self.pending else { return };
        match active.result.try_recv() {
            Err(TryRecvError::Empty) => u
                .ctx()
                .request_repaint_after(std::time::Duration::from_millis(125)),
            result => {
                self.pending = None;
                match result.unwrap_or(Err(Issue::Storage)) {
                    Ok(info) => self.info = info,
                    Err(e) => self.error = Some(e),
                }
            }
        }
    }
    pub fn open_folder(&mut self, hwnd: HWND) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let Some(dir) = self.info.downloaded.as_deref().and_then(Path::parent) else {
            return;
        };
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
        if result as isize <= 32 {
            self.error = Some(Issue::Storage)
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, en: bool) -> Option<Command> {
        let t = |zh, eng| if en { eng } else { zh };
        let mut job = None;
        let mut action = None;
        let busy = self.pending.is_some();
        let mut automatic = self.info.automatic;
        body(ui, "updates", |u| {
            group(u, |u| {
                u.horizontal(|u| {
                    u.set_height(ROW);
                    u.label(RichText::new(format!("AgentMochi   v{CURRENT}")).size(18.));
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        hint(
                            u,
                            t("开发预发布  ·  Windows x64", "Development  ·  Windows x64"),
                        );
                    });
                });
                let status = if let Some(work) = &self.pending {
                    match work.action {
                        Job::Check => t("正在获取并验证发布清单…", "Checking the signed release…"),
                        Job::Download { .. } => {
                            t("正在下载并校验文件…", "Downloading and verifying…")
                        }
                        _ => t("正在读取设置…", "Reading preferences…"),
                    }
                } else if self.info.failed {
                    t(
                        "自动检查未完成，可手动重试。",
                        "Last check failed. Retry manually.",
                    )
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
                        t("自动检查更新", "Check for updates automatically"),
                        &mut automatic,
                    )
                });
                if automatic != self.info.automatic {
                    job = Some(Job::SetAutomatic(automatic));
                }
                hint(
                    u,
                    t(
                        "每天最多自动检查一次 GitHub 发布记录。下载和安装均由你确认。",
                        "Check GitHub at most once a day. Download and installation are manual.",
                    ),
                );
            });
            if let Some(version) = &self.info.latest {
                group(u, |u| {
                    u.label(format!(
                        "v{version}   ·   {}",
                        t("发布清单已验证", "Signed manifest verified")
                    ));
                    u.add_space(4.);
                    u.horizontal_wrapped(|u| {
                        for (kind, label, bytes) in [
                            (
                                Artifact::Installer,
                                t("下载安装包", "Download installer"),
                                self.info.installer_bytes,
                            ),
                            (
                                Artifact::Portable,
                                t("下载便携包", "Download ZIP"),
                                self.info.portable_bytes,
                            ),
                        ] {
                            let name = format!("{label}   {:.2} MiB", bytes as f64 / 1048576.);
                            if u.add_enabled(!busy, Button::new(name)).clicked() {
                                job = Some(Job::Download {
                                    version: version.clone(),
                                    kind,
                                });
                            }
                        }
                    });
                    if let Some(path) = &self.info.downloaded {
                        u.add_space(6.);
                        let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
                        hint(u, format!("{}   {name}", t("校验通过", "Verified")));
                        u.horizontal(|u| {
                            if u.button(t("打开目录", "Open folder")).clicked() {
                                action = Some(Command::UpdateFolder);
                            }
                            hint(
                                u,
                                t(
                                    "请先从托盘退出，再安装或解压到新目录。",
                                    "Exit from the tray before installing or extracting.",
                                ),
                            );
                        });
                    } else {
                        hint(
                            u,
                            t(
                                "下载后校验 SHA-256，文件不会自行运行。",
                                "SHA-256 is checked after download. Files never run automatically.",
                            ),
                        );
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
            let cancellable = self
                .pending
                .as_ref()
                .is_some_and(|p| matches!(p.action, Job::Check | Job::Download { .. }));
            if cancellable {
                if u.button(t("取消", "Cancel")).clicked() {
                    self.cancel();
                }
            } else if u
                .add_enabled_ui(!busy, |u| {
                    primary(u, t("检查更新", "Check for updates")).clicked()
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
                hint(u, error.label(en));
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
                info.downloaded = Some(Artifact::Installer.name(CURRENT).unwrap().into());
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
