//! Settings and the system input method live only while the form is open.
//! The two private, inherited pipes carry typed UI messages. The API key
//! stays in the editor process, which uses the normal local account worker.
use crate::{
    AccountCreator,
    interact::{Preview, Request, View},
    settings_window::SettingsWindow,
    tray,
};
use agentmochi_core::{model::Account, settings::SettingsForm, sprites::Links};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    ptr::null_mut,
    rc::Rc,
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::CREATE_NO_WINDOW,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

pub(crate) const MESSAGE: u32 = WM_APP + 37;
// Allow 128 four-byte UTF-8 aliases plus account metadata and the initial form.
const LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize, Copy, Clone)]
pub(crate) enum Page {
    General,
    Add,
    Relay(u64),
    Connection(u64),
}
#[derive(Serialize, Deserialize)]
enum Input {
    Start(Box<SettingsForm>, String, Page, Box<Links>, Vec<Account>),
    Accounts(Vec<Account>),
    Sprites(Box<Links>),
    Show(Page),
    Privacy(bool),
    Saved(Box<SettingsForm>),
    Notice(String),
    Error(String),
    Stop,
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Reply {
    InstallerReady,
    PrivacyApplied(bool),
    Save(Box<SettingsForm>),
    Details(u64),
    Created,
    Session(String),
    Preview(Preview),
    Closed,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid settings message")
}
fn receive<T: DeserializeOwned>(input: &mut impl BufRead) -> io::Result<T> {
    let mut line = Vec::new();
    let n = input.take(LIMIT + 1).read_until(b'\n', &mut line)?;
    if n as u64 > LIMIT || line.last() != Some(&b'\n') {
        return Err(invalid());
    }
    serde_json::from_slice(&line).map_err(|_| invalid())
}
fn send(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| invalid())?;
    bytes.push(b'\n');
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    out.write_all(&bytes)?;
    out.flush()
}

pub(crate) struct Client {
    awaiting_save: Option<SettingsForm>,
    child: Child,
    tx: SyncSender<Input>,
    pub replies: Receiver<Reply>,
    privacy: bool,
    privacy_pending: bool,
    links: Links,
    taskbar_accounts: Vec<Account>,
    notice: String,
}

fn taskbar_accounts(panel: &crate::Panel, private: bool) -> Vec<Account> {
    let mut accounts: Vec<_> = panel
        .rows
        .iter()
        .map(|row| (&row.account, row.private))
        .chain(
            panel
                .inactive_accounts
                .iter()
                .map(|account| (account, false)),
        )
        .map(|(account, hidden)| Account {
            id: account.id,
            provider: account.provider,
            enabled: account.enabled,
            alias: if private || hidden {
                String::new()
            } else {
                account
                    .alias
                    .chars()
                    .take(agentmochi_core::accounts::MAX_ALIAS_CHARS)
                    .collect()
            },
        })
        .collect();
    accounts.sort_by_key(|a| a.id);
    accounts
}

impl Client {
    pub fn start(
        exe: &Path,
        tray: HWND,
        form: SettingsForm,
        panel: &crate::Panel,
        accounts: Page,
    ) -> io::Result<Self> {
        let mut child = Command::new(exe)
            .arg("--settings-window")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        unsafe {
            AllowSetForegroundWindow(child.id());
        }
        let mut input = child.stdin.take().ok_or_else(invalid)?;
        let output = BufReader::new(child.stdout.take().ok_or_else(invalid)?);
        let (tx, commands) = mpsc::sync_channel::<Input>(8);
        let (answers, replies) = mpsc::sync_channel(16);
        let hwnd = tray as isize;
        // Never wait for a pipe on the tray's message thread. Dropping the
        // client closes stdin even if the user exits from the tray menu.
        thread::Builder::new()
            .name("settings-send".into())
            .spawn(move || {
                for msg in commands {
                    if send(&mut input, &msg).is_err() {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("settings-recv".into())
            .spawn(move || {
                read_replies(output, answers, || unsafe {
                    PostMessageW(hwnd as HWND, MESSAGE, 0, 0);
                });
            })?;
        let privacy = form.privacy;
        let links = if privacy {
            Links::default()
        } else {
            panel.sprite_links
        };
        let notice = panel.notice.clone();
        let taskbar_accounts = taskbar_accounts(panel, privacy);
        tx.try_send(Input::Start(
            Box::new(form),
            notice.clone(),
            accounts,
            Box::new(links),
            taskbar_accounts.clone(),
        ))
        .map_err(|_| invalid())?;
        Ok(Self {
            child,
            awaiting_save: None,
            tx,
            replies,
            privacy,
            privacy_pending: false,
            links,
            taskbar_accounts,
            notice,
        })
    }
    pub fn recall(&mut self, accounts: Page) -> bool {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return false;
        }
        unsafe {
            AllowSetForegroundWindow(self.child.id());
        }
        !matches!(
            self.tx.try_send(Input::Show(accounts)),
            Err(mpsc::TrySendError::Disconnected(_))
        )
    }
    pub fn acknowledge_privacy(&mut self, applied: bool) {
        if self.privacy == applied {
            self.privacy_pending = false;
        }
    }

    pub fn privacy_applied(&self, value: bool) -> bool {
        !self.privacy_pending && self.privacy == value
    }

    pub fn expect_save(&mut self, mut form: SettingsForm) {
        form.privacy_write = agentmochi_core::settings::PrivacyWrite::FromForm;
        self.awaiting_save = Some(form);
    }
    pub fn update(
        &mut self,
        panel: &crate::Panel,
        settings: &agentmochi_core::settings::Settings,
        refresh: u32,
    ) {
        let privacy = settings.privacy;
        // A queued save can still fail. Only acknowledge an observed snapshot,
        // even if two saves produced exactly the same notice text.
        if let Some(expected) = &self.awaiting_save {
            let saved = SettingsForm::from_parts(settings, &panel.preferences, refresh);
            if saved == *expected && self.tx.try_send(Input::Saved(Box::new(saved))).is_ok() {
                self.awaiting_save = None;
            }
        }
        let notice = panel.notice.as_str();
        let links = panel.sprite_links;
        let taskbar_accounts = taskbar_accounts(panel, privacy);
        if self.taskbar_accounts != taskbar_accounts
            && self
                .tx
                .try_send(Input::Accounts(taskbar_accounts.clone()))
                .is_ok()
        {
            self.taskbar_accounts = taskbar_accounts;
        }
        // Only one outstanding change. Its acknowledgement wakes the parent
        // to send a newer setting even when the regular timer is unavailable.
        if !self.privacy_pending
            && self.privacy != privacy
            && self.tx.try_send(Input::Privacy(privacy)).is_ok()
        {
            self.privacy = privacy;
            self.privacy_pending = true;
        }
        let links = if privacy { Links::default() } else { links };
        if self.links != links && self.tx.try_send(Input::Sprites(Box::new(links))).is_ok() {
            self.links = links;
        }
        if self.notice != notice && self.tx.try_send(Input::Notice(notice.into())).is_ok() {
            self.notice = notice.into();
        }
    }
    pub fn error(&self, message: String) {
        let _ = self.tx.try_send(Input::Error(message));
    }
}

// Only the editor can signal an orderly close. Wake the tray after dropping the
// channel on EOF, so even a child that fails before creating its window is seen.
fn read_replies(mut output: impl BufRead, answers: SyncSender<Reply>, wake: impl Fn()) {
    while let Ok(reply) = receive(&mut output) {
        let done = matches!(reply, Reply::Closed);
        if answers.send(reply).is_err() {
            return;
        }
        wake();
        if done {
            return;
        }
    }
    drop(answers);
    wake();
}

fn reply(value: Reply) -> io::Result<()> {
    send(&mut io::stdout().lock(), &value)
}

/// Only a user action in this process can start a test. No user-supplied
/// string is interpreted as a path, executable, or command from the pipes.
pub fn run(creator: AccountCreator, mut services: crate::services::Services) -> io::Result<()> {
    let connector = services.connector;
    let mut input = BufReader::new(io::stdin());
    let Input::Start(form, notice, accounts, links, taskbar_accounts) = receive(&mut input)? else {
        return Err(invalid());
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let requests = Rc::new(RefCell::new(Vec::new()));
    let window = SettingsWindow::create(null_mut(), requests.clone()).ok_or_else(invalid)?;
    let hwnd = window.hwnd as isize;
    let (tx, rx) = mpsc::sync_channel(8);
    thread::Builder::new()
        .name("settings-events".into())
        .spawn(move || {
            while let Ok(event) = receive::<Input>(&mut input) {
                if tx.send(event).is_err() {
                    return;
                }
                unsafe {
                    PostMessageW(hwnd as HWND, MESSAGE, 0, 0);
                }
            }
            let _ = tx.send(Input::Stop);
            unsafe {
                PostMessageW(hwnd as HWND, MESSAGE, 0, 0);
            }
        })?;
    let icon = tray::create_icon().ok();
    if let Some(icon) = icon {
        unsafe {
            SendMessageW(window.hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            SendMessageW(window.hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
        }
    }
    let create: AccountCreator = Arc::new(move |p, alias, key| {
        let id = creator(p, alias, key)?;
        let _ = reply(Reply::Created);
        Some(id)
    });
    let connect = Arc::new(move |job| {
        let notify = !matches!(job, crate::connections::Job::Inspect);
        let mut report = connector(job)?;
        if let Some(reading) = report.session.take() {
            reply(Reply::Session(reading)).map_err(|_| crate::connections::State::Failed)?;
        } else if notify {
            let _ = reply(Reply::Created);
        }
        Ok(report)
    });
    services.connector = connect;
    // The update worker signals the tray only once the installer has
    // confirmed its destination. No executable name crosses this pipe.
    let updates = services.updates;
    services.updates = Arc::new(move |job, cancel| {
        let installing = matches!(job, agentmochi_core::update::Job::Install { .. });
        let info = updates(job, cancel)?;
        if installing {
            reply(Reply::InstallerReady).map_err(|_| agentmochi_core::update::Issue::Installer)?;
        }
        Ok(info)
    });
    window.start_form(*form, &notice, create, accounts, services);
    window.update_taskbar_accounts(taskbar_accounts);
    window.update_links(*links);
    let mut msg = MSG::default();
    'editor: while window.visible() {
        if unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } <= 0 {
            break;
        }
        if msg.message == MESSAGE {
            for event in rx.try_iter() {
                match event {
                    Input::Stop => break 'editor,
                    Input::Show(accounts) => window.recall(accounts),
                    Input::Notice(s) => window.update_notice(&s),
                    Input::Saved(form) => window.update_saved(*form),
                    Input::Sprites(links) => window.update_links(*links),
                    Input::Accounts(taskbar_accounts) => {
                        window.update_taskbar_accounts(taskbar_accounts)
                    }
                    Input::Privacy(enabled) => {
                        window.update_privacy(enabled);
                        window.flush_redraw();
                        reply(Reply::PrivacyApplied(enabled))?;
                    }
                    Input::Error(s) => window.set_notice(Some(s)),
                    Input::Start(..) => return Err(invalid()),
                }
            }
        } else {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        for request in requests.take() {
            match request {
                Request::SaveSettings(form) => reply(Reply::Save(form))?,
                Request::Open(View::Account(id)) => reply(Reply::Details(id))?,
                Request::Preview(preview) => reply(Reply::Preview(preview))?,
                _ => return Err(invalid()),
            }
        }
    }
    window.finish_work();
    window.destroy();
    if let Some(icon) = icon {
        unsafe {
            DestroyIcon(icon);
        }
    }
    let _ = reply(Reply::Closed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn taskbar_accounts_fit_the_start_message_and_redact_private_names() {
        use agentmochi_core::{
            accounts::{MAX_ACCOUNTS, MAX_ALIAS_CHARS},
            model::Provider,
            settings::Settings,
            summary::Preferences,
        };
        let mut panel = crate::Panel::default();
        for i in 0..MAX_ACCOUNTS {
            panel.inactive_accounts.push(Account {
                id: u64::MAX - i as u64,
                provider: Provider::GithubCopilot,
                alias: "🌿".repeat(MAX_ALIAS_CHARS),
                enabled: false,
            });
        }
        let accounts = taskbar_accounts(&panel, false);
        let mut form = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
        form.provider_layout.account_ids = Some(accounts.iter().map(|a| a.id).collect());
        let mut bytes = Vec::new();
        send(
            &mut bytes,
            &Input::Start(
                Box::new(form),
                String::new(),
                Page::General,
                Box::default(),
                accounts.clone(),
            ),
        )
        .unwrap();
        let Input::Start(_, _, _, _, list) = receive(&mut bytes.as_slice()).unwrap() else {
            panic!()
        };
        assert_eq!(list, accounts);
        assert!(
            taskbar_accounts(&panel, true)
                .iter()
                .all(|a| a.alias.is_empty())
        );
    }

    #[test]
    fn only_an_explicit_close_counts_as_an_orderly_exit() {
        use std::sync::mpsc::TryRecvError;
        for data in [b"".as_slice(), b"broken\n"] {
            let (tx, rx) = mpsc::sync_channel(1);
            let notified = std::cell::Cell::new(false);
            read_replies(data, tx, || {
                assert!(matches!(rx.try_recv(), Err(TryRecvError::Disconnected)));
                notified.set(true);
            });
            assert!(notified.get());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        read_replies(b"\"Closed\"\n".as_slice(), tx, || {
            assert!(matches!(rx.try_recv(), Ok(Reply::Closed)));
        });
    }

    #[test]
    fn pipe_rejects_unrelated_actions_and_truncated_or_oversize_messages() {
        for mut raw in [
            b"\"Exit\"\n".as_slice(),
            b"\"Created\"",
            b"{\"Refresh\":1}\n",
            b"{\"key\":\"dummy\"}\n",
        ] {
            assert!(receive::<Reply>(&mut raw).is_err());
        }
        let mut huge = vec![b' '; LIMIT as usize];
        huge.extend_from_slice(b"\"Created\"\n");
        assert!(receive::<Reply>(&mut huge.as_slice()).is_err());
        let mut out = vec![];
        send(&mut out, &Reply::Details(7)).unwrap();
        assert!(matches!(
            receive(&mut out.as_slice()),
            Ok(Reply::Details(7))
        ));
        let mut out = vec![];
        send(&mut out, &Reply::PrivacyApplied(true)).unwrap();
        assert!(matches!(
            receive(&mut out.as_slice()),
            Ok(Reply::PrivacyApplied(true))
        ));
    }
}
