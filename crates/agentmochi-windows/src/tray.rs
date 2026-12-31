//! 原生 Win32 托盘宿主：隐藏顶层窗口、单实例互斥、图标、右键菜单与退出清理。
//!
//! 窗口过程只通过共享引用和 `Cell` 修改状态，不保留 `&mut`；
//! 可能重入的系统调用之前必须释放界面借用。

use crate::{
    Action, AlertChange, Panel, TrayBackground, TrayError, UiEvent,
    autostart::{self, AutostartError, AutostartState, HkcuRun},
    character_window, details, icon,
    interact::{Request, View},
    lifecycle::{EnsureOutcome, TrayLifecycle},
    menu, overlay,
    panels::{Window, dialog::Information},
    ring::Face,
    settings_host, wide,
};
use agentmochi_core::settings::{Language, localized};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    path::PathBuf,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT,
        WPARAM,
    },
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
        GetDC, ReleaseDC,
    },
    System::{
        Console::FreeConsole,
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, ReleaseMutex},
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIM_SETFOCUS, NIM_SETVERSION, NIS_HIDDEN, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, EndMenu, GWLP_USERDATA,
            GetCursorPos, GetMessageW, GetWindowLongPtrW, HICON, HMENU, ICONINFO, KillTimer,
            MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
            RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetTimer,
            SetWindowLongPtrW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
            TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE,
            WM_ENDSESSION, WM_LBUTTONUP, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP,
            WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
        },
    },
};

pub(crate) mod alerts;
mod notification_area;
use notification_area::{Hover, Input};

const CLASS_NAME: &str = "AgentMochiTrayWindow";
const WINDOW_TITLE: &str = "AgentMochi Tray";
/// `Local\` 命名空间按登录会话隔离。
const INSTANCE_MUTEX: &str = r"Local\AgentMochi.Tray";
const TRAY_ICON_ID: u32 = 1;
const CALLBACK_MESSAGE: u32 = WM_APP + 1;
const TIMER_ID: usize = 1;
const RETRY_INTERVAL_MS: u32 = 500;
const MAX_SHELL_ATTEMPTS: u32 = 20;
pub(crate) const TOOLTIP: &str = "AgentMochi";
const SUMMARY_TIMER_ID: usize = 2;
const SUMMARY_POLL_MS: u32 = 500;
const ID_ABOUT: u32 = 1;
const ID_AUTOSTART: u32 = 2;
const ID_EXIT: u32 = 3;
const ID_SHOW: u32 = 4;
const ID_OVERVIEW: u32 = 5;
const ID_REFRESH_PICK: u32 = 6;
const ID_SETTINGS: u32 = 7;
const ID_PRIVACY: u32 = 8;
/// 覆盖窗和明细窗投递请求的自定义消息。
pub(crate) const REQUEST_MESSAGE: u32 = WM_APP + 2;

/// 把界面请求排队并唤醒托盘消息循环；不在这里借用后台服务。
pub(crate) fn post_request(
    tray_hwnd: HWND,
    requests: &Rc<RefCell<Vec<Request>>>,
    request: Request,
) {
    if let Ok(mut queue) = requests.try_borrow_mut() {
        queue.push(request);
    }
    unsafe {
        PostMessageW(tray_hwnd, REQUEST_MESSAGE, 0, 0);
    }
}

const ACTIVATE: u32 = WM_APP + 3;
pub(crate) const GEOMETRY_READY: u32 = WM_APP + 4;
pub(crate) const FIRST_OPEN: u32 = WM_APP + 5;
const FIRST_PANEL: u32 = WM_APP + 6;
pub(crate) const INDICATOR_CLICK: u32 = WM_APP + 7;
const PRIVACY_UPDATED: u32 = WM_APP + 8;

pub fn run(
    background: Option<Box<dyn TrayBackground>>,
    interactive: bool,
) -> Result<(), TrayError> {
    // 每屏 DPI 感知让摘要窗按主屏缩放定位和绘制；清单已设置时忽略失败。
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Only non-editable windows run here. The editor owns its own thread
        // and process so input methods stay fully available for text entry.
        let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(
            windows_sys::Win32::System::Threading::GetCurrentThreadId(),
        );
    }
    let Some(_instance) = InstanceLock::acquire(INSTANCE_MUTEX)? else {
        if interactive {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId,
            };
            for _ in 0..40 {
                unsafe {
                    let host = FindWindowW(wide(CLASS_NAME).as_ptr(), wide(WINDOW_TITLE).as_ptr());
                    if !host.is_null() && GetWindowLongPtrW(host, GWLP_USERDATA) != 0 {
                        let mut pid = 0;
                        GetWindowThreadProcessId(host, &mut pid);
                        if pid != 0 {
                            AllowSetForegroundWindow(pid);
                        }
                        if PostMessageW(host, ACTIVATE, 0, 0) != 0 {
                            return Ok(());
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            return Err(TrayError::Window(0));
        }
        return Ok(());
    };
    let exe = std::env::current_exe().map_err(|_| TrayError::Executable)?;
    let hicon = create_icon()?;
    let module = unsafe { GetModuleHandleW(null()) };
    if module.is_null() {
        let code = unsafe { GetLastError() };
        unsafe { DestroyIcon(hicon) };
        return Err(TrayError::Module(code));
    }
    let class_name = wide(CLASS_NAME);
    let window_name = wide(WINDOW_TITLE);
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: hicon,
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: hicon,
    };
    if unsafe { RegisterClassExW(&window_class) } == 0 {
        let code = unsafe { GetLastError() };
        unsafe { DestroyIcon(hicon) };
        return Err(TrayError::Class(code));
    }
    // 隐藏的顶层窗口（无 WS_VISIBLE），用于接收 TaskbarCreated 广播。
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            window_name.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        )
    };
    if hwnd.is_null() {
        let code = unsafe { GetLastError() };
        unsafe { DestroyIcon(hicon) };
        return Err(TrayError::Window(code));
    }
    let taskbar_name = wide("TaskbarCreated");
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(taskbar_name.as_ptr()) };
    if taskbar_created_msg == 0 {
        let code = unsafe { GetLastError() };
        unsafe {
            DestroyWindow(hwnd);
            DestroyIcon(hicon);
        }
        return Err(TrayError::Message(code));
    }
    // 摘要窗创建失败不影响托盘：此时任务栏摘要退回托盘提示。
    let requests = Rc::new(RefCell::new(Vec::<Request>::new()));
    let summary_window = overlay::Overlay::create(hwnd, Rc::clone(&requests));
    let runtime = Box::new(TrayRuntime {
        hwnd,
        icon: Cell::new(hicon),
        shell_hidden: Cell::new(false),
        refreshing: Cell::new(false),
        ball_icon: Cell::new(null_mut()),
        ball_state: RefCell::new(None),
        rotation: RefCell::default(),
        shell_hover: Cell::default(),
        lifecycle: Cell::new(TrayLifecycle::new(MAX_SHELL_ATTEMPTS)),
        taskbar_created_msg,
        rich_callbacks: Cell::new(false),
        timer_armed: Cell::new(false),
        summary_timer_armed: Cell::new(false),
        console_detached: Cell::new(false),
        exit_code: Cell::new(0),
        destroyed: Cell::new(false),
        released: Cell::new(false),
        overlay: RefCell::new(summary_window),
        details: RefCell::new(None),
        information: RefCell::new(None),
        settings_window: RefCell::new(None),
        character: RefCell::new(None),
        notices: RefCell::default(),
        private: Cell::new(false),
        menu: Cell::new(MenuState::Closed),
        requests,
        background: RefCell::new(background),
        background_started: Cell::new(false),
        exe,
    });
    let runtime_ptr = runtime.as_ref() as *const TrayRuntime;
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, runtime_ptr as isize) };

    match start_lifecycle(&runtime) {
        EnsureOutcome::Visible => {
            detach_console(&runtime);
            start_background(&runtime);
            start_overlay(&runtime);
        }
        EnsureOutcome::RetryPending => {
            if !arm_timer(&runtime) {
                runtime.exit_code.set(1);
                request_destroy(&runtime);
            } else {
                start_background(&runtime);
            }
        }
        EnsureOutcome::Failed => {
            runtime.exit_code.set(1);
            request_destroy(&runtime);
        }
        EnsureOutcome::Updated | EnsureOutcome::Noop => start_background(&runtime),
    }

    if interactive && runtime.exit_code.get() == 0 {
        unsafe {
            PostMessageW(hwnd, ACTIVATE, 0, 0);
        }
    }
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    let exit_code = loop {
        let result = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if result == -1 {
            break 2;
        }
        if result == 0 {
            break msg.wParam as i32;
        }
        unsafe {
            if msg.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_KEYDOWN
                && msg.wParam == 9
            {
                use windows_sys::Win32::UI::{
                    Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_SHIFT},
                    WindowsAndMessaging::{
                        GWL_STYLE, GetNextDlgTabItem, GetParent, GetWindowLongW, WS_CHILD,
                    },
                };
                let parent = GetParent(msg.hwnd);
                // GetParent returns the owner for a popup. Its own Tab handler
                // must receive the key; only dialog children participate here.
                if !parent.is_null() && GetWindowLongW(msg.hwnd, GWL_STYLE) as u32 & WS_CHILD != 0 {
                    let next = GetNextDlgTabItem(
                        parent,
                        msg.hwnd,
                        (GetKeyState(VK_SHIFT as i32) < 0) as i32,
                    );
                    if !next.is_null() {
                        SetFocus(next);
                        continue;
                    }
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    };
    // GetMessageW 失败、外部 WM_QUIT 或正常退出都走同一幂等清理，随后清除 userdata。
    release_resources(&runtime);
    if !runtime.destroyed.get() {
        runtime.destroyed.set(true);
        unsafe {
            DestroyWindow(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
    }
    match exit_code {
        0 => Ok(()),
        1 => Err(TrayError::ShellNotReady),
        code => Err(TrayError::MessageLoop(code as u32)),
    }
}

pub(crate) struct InstanceLock {
    handle: HANDLE,
}

impl InstanceLock {
    // Preview builds have a different tray mutex and window class. They must
    // still compete for the same physical slot as a regular desktop instance.
    pub(crate) fn summary_slot(title: &str) -> Option<Self> {
        Self::claim_slot(r"Local\AgentMochi.TaskbarSlot", title)
    }

    #[cfg(all(test, target_env = "msvc"))]
    pub(crate) fn fixture_slot(inbox: HWND) -> Self {
        Self::acquire(&format!(
            r"Local\AgentMochi.Test.{}.{inbox:p}",
            std::process::id()
        ))
        .unwrap()
        .unwrap()
    }

    fn claim_slot(name: &str, title: &str) -> Option<Self> {
        let lock = Self::acquire(name).ok()??;
        // Older builds predate this lock. Their summary HWND stays alive
        // during auto-hide, so a visibility/rectangle check would race.
        let existing = unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(null(), wide(title).as_ptr())
        };
        existing.is_null().then_some(lock)
    }

    fn acquire(name: &str) -> Result<Option<Self>, TrayError> {
        let name_w = wide(name);
        unsafe {
            let handle = CreateMutexW(null(), 1, name_w.as_ptr());
            if handle.is_null() {
                return Err(TrayError::Instance(GetLastError()));
            }
            let last = GetLastError();
            if last == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self { handle }))
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}

struct TrayRuntime {
    hwnd: HWND,
    icon: Cell<HICON>,
    shell_hidden: Cell<bool>,
    refreshing: Cell<bool>,
    ball_icon: Cell<HICON>,
    ball_state: RefCell<Option<BallState>>,
    rotation: RefCell<crate::ring::strip::Rotation>,
    shell_hover: Cell<Hover>,
    lifecycle: Cell<TrayLifecycle>,
    taskbar_created_msg: u32,
    rich_callbacks: Cell<bool>,
    timer_armed: Cell<bool>,
    summary_timer_armed: Cell<bool>,
    console_detached: Cell<bool>,
    exit_code: Cell<i32>,
    destroyed: Cell<bool>,
    released: Cell<bool>,
    overlay: RefCell<Option<Rc<overlay::Overlay>>>,
    details: RefCell<Option<Rc<details::Details>>>,
    information: RefCell<Option<Rc<Window<Information>>>>,
    settings_window: RefCell<Option<settings_host::Client>>,
    character: RefCell<Option<Rc<character_window::CharacterWindow>>>,
    notices: RefCell<alerts::Notices>,
    private: Cell<bool>,
    menu: Cell<MenuState>,
    requests: Rc<RefCell<Vec<Request>>>,
    background: RefCell<Option<Box<dyn TrayBackground>>>,
    background_started: Cell<bool>,
    exe: PathBuf,
}

fn start_background(runtime: &TrayRuntime) {
    if runtime.background_started.replace(true) {
        return;
    }
    if let Some(service) = runtime.background.borrow_mut().as_mut() {
        let notify = runtime.hwnd as isize;
        crate::taskbar::trace("startup", None, std::time::Duration::ZERO);
        service.start_with_panel_events(
            Box::new(move || crate::taskbar::post_owned(notify, FIRST_PANEL)),
            Box::new(move || crate::taskbar::post_owned(notify, PRIVACY_UPDATED)),
        );
    }
}

fn stop_background(runtime: &TrayRuntime) {
    if !runtime.background_started.replace(false) {
        return;
    }
    if let Some(service) = runtime.background.borrow_mut().as_mut() {
        service.stop();
    }
}

pub(crate) fn create_icon() -> Result<HICON, TrayError> {
    create_pixels(icon::render_bgra())
}
fn create_pixels(pixels: Vec<u8>) -> Result<HICON, TrayError> {
    let size = icon::ICON_SIZE as i32;
    unsafe {
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err(TrayError::Icon(GetLastError()));
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size;
        bmi.bmiHeader.biHeight = -size;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = 0; // BI_RGB
        let mut bits: *mut c_void = null_mut();
        let color = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let color_err = GetLastError();
        ReleaseDC(null_mut(), screen_dc);
        if color.is_null() || bits.is_null() {
            if !color.is_null() {
                DeleteObject(color);
            }
            return Err(TrayError::Icon(color_err));
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        let stride = ((size + 15) / 16) * 2;
        let mask_bits = vec![0u8; (stride * size) as usize];
        let mask = CreateBitmap(size, size, 1, 1, mask_bits.as_ptr().cast());
        let mask_err = GetLastError();
        if mask.is_null() {
            DeleteObject(color);
            return Err(TrayError::Icon(mask_err));
        }
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let hicon = CreateIconIndirect(&info);
        let icon_err = GetLastError();
        DeleteObject(mask);
        DeleteObject(color);
        if hicon.is_null() {
            return Err(TrayError::Icon(icon_err));
        }
        Ok(hicon)
    }
}

fn copy_wide_fixed(dest: &mut [u16], text: &str) {
    dest.fill(0);
    let max = dest.len().saturating_sub(1);
    for (slot, unit) in dest.iter_mut().take(max).zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn notify_data(hwnd: HWND, hicon: HICON) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON,
        uCallbackMessage: CALLBACK_MESSAGE,
        hIcon: hicon,
        ..Default::default()
    }
}

// Start hidden until the first panel snapshot picks the single visible route.
// This also applies when Explorer recreates a previously hidden registration.
fn register_shell(runtime: &TrayRuntime, operation: u32) -> bool {
    let hidden = runtime.background.try_borrow().is_ok_and(|bg| bg.is_some());
    if !generic_shell(runtime, operation, hidden) {
        return false;
    }
    // The negotiated version is lost on each NIM_ADD. Explorer can also
    // preserve an icon on TaskbarCreated; negotiate on that path as well.
    let mut data = notify_data(runtime.hwnd, null_mut());
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let rich = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) } != 0;
    runtime.rich_callbacks.set(rich);
    // Version 4 keeps an accessible name without NIF_SHOWTIP. Clear it on
    // legacy shells so they don't open a native tooltip over our card.
    data.uFlags = NIF_TIP;
    if rich {
        copy_wide_fixed(&mut data.szTip, TOOLTIP);
    }
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    true
}

fn generic_shell(runtime: &TrayRuntime, operation: u32, hidden: bool) -> bool {
    let mut data = notify_data(runtime.hwnd, runtime.icon.get());
    data.uFlags |= NIF_STATE;
    data.dwStateMask = NIS_HIDDEN;
    data.dwState = if hidden { NIS_HIDDEN } else { 0 };
    if unsafe { Shell_NotifyIconW(operation, &data) } == 0 {
        return false;
    }
    runtime.shell_hidden.set(hidden);
    runtime.ball_state.replace(None);
    true
}

unsafe fn shell_delete(hwnd: HWND) -> bool {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data) != 0 }
}

fn start_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.start(|| register_shell(runtime, NIM_ADD));
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn retry_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.retry(|| register_shell(runtime, NIM_ADD));
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn taskbar_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.on_taskbar_created(
        || register_shell(runtime, NIM_MODIFY),
        || register_shell(runtime, NIM_ADD),
    );
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn arm_summary_timer(runtime: &TrayRuntime) -> bool {
    if runtime.summary_timer_armed.get() {
        return true;
    }
    let timer = unsafe { SetTimer(runtime.hwnd, SUMMARY_TIMER_ID, SUMMARY_POLL_MS, None) };
    if timer == 0 {
        false
    } else {
        runtime.summary_timer_armed.set(true);
        true
    }
}

fn disarm_summary_timer(runtime: &TrayRuntime) {
    if runtime.summary_timer_armed.replace(false) {
        unsafe { KillTimer(runtime.hwnd, SUMMARY_TIMER_ID) };
    }
}

/// 托盘可见后启动摘要轮询并立即绘制一次。
fn start_overlay(runtime: &TrayRuntime) {
    if arm_summary_timer(runtime) {
        refresh_summary(runtime, Refresh::Poll);
    } else {
        let _ = generic_shell(runtime, NIM_MODIFY, false);
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Refresh {
    Poll,
    FirstPanel,
    Relayout,
    GeometryReady,
    FirstOpen,
}

/// 从内存读取最新摘要与面板；只在摘要或位置变化时重绘，避免无谓刷新。
fn refresh_summary(runtime: &TrayRuntime, cause: Refresh) {
    // Shell calls can dispatch nested window messages. Never publish two
    // snapshots in reverse order. The regular timer observes newer data.
    if runtime.refreshing.replace(true) {
        return;
    }
    refresh_once(runtime, cause);
    runtime.refreshing.set(false);
    #[cfg(test)]
    desktop_notify::observe(runtime);
}

fn refresh_once(runtime: &TrayRuntime, cause: Refresh) {
    // 后台任务可能正被 start/stop 借用，此时跳过本次刷新，避免借用冲突。
    // 只读一次 panel，摘要与账号读数来自同一份快照。
    let panel_only = matches!(
        cause,
        Refresh::GeometryReady | Refresh::FirstOpen | Refresh::Relayout
    );
    let (panel, updates) = match runtime.background.try_borrow() {
        Ok(background) => match background.as_ref() {
            Some(service) => {
                if panel_only {
                    (service.panel(), None)
                } else {
                    let snapshot = service.snapshot();
                    (
                        snapshot.panel,
                        Some((
                            snapshot.settings,
                            snapshot.refresh_seconds,
                            service.take_events(),
                        )),
                    )
                }
            }
            // Running without a usable data directory still has a product tip.
            None if runtime.shell_hover.get() != Hover::Idle => (Panel::default(), None),
            None => return,
        },
        Err(_) => return,
    };
    if cause == Refresh::FirstPanel {
        crate::dashboard::first_preferences(
            runtime.hwnd,
            panel.account_at(0),
            panel.language.is_en(),
        );
    }
    let privacy_changed = updates
        .as_ref()
        .is_some_and(|(settings, _, _)| settings.privacy != runtime.private.get());
    if privacy_changed {
        cancel_privacy_menu(runtime);
    }
    let entered_privacy = privacy_changed && !runtime.private.get();
    if entered_privacy {
        dismiss_tooltip(runtime);
        crate::dashboard::close_unprotected(runtime.hwnd);
    }
    let window = runtime.overlay.borrow().clone();
    // Only check the pointer after the Shell has reported activity. A
    // missing close event (e.g. the overflow flyout closed) cannot pin a tip.
    let anchor = if runtime.shell_hover.get() != Hover::Idle && !runtime.shell_hidden.get() {
        notification_area::under_pointer(runtime.hwnd)
    } else {
        None
    };
    if anchor.is_none() && runtime.shell_hover.get() != Hover::Idle {
        shell_input(runtime, Input::Leave);
    }
    let hovering = window.as_ref().is_some_and(|w| w.hovering())
        || anchor.is_some()
            && matches!(runtime.shell_hover.get(), Hover::Tracking | Hover::Preview);
    let page = runtime
        .rotation
        .borrow_mut()
        .page(&panel, hovering, std::time::Instant::now());
    if let Some(window) = window.as_ref() {
        window.refresh(
            &panel,
            page,
            matches!(
                cause,
                Refresh::Poll | Refresh::FirstPanel | Refresh::FirstOpen
            ),
            || hide_shell(runtime),
        );
    }
    if runtime.destroyed.get() {
        return;
    }
    if !window.as_ref().is_some_and(|w| w.reserved()) {
        let shows_account = update_ball(runtime, BallState::new(&panel, page, icon::light()));
        if let (Some(anchor), Some(window)) = (anchor, &window)
            && runtime.shell_hover.get() == Hover::Preview
            && !runtime.shell_hidden.get()
        {
            window.show_shell_tip(anchor, &panel, shows_account.then_some(page));
        }
    }
    let Some((settings, refresh_seconds, ui_events)) = updates else {
        return;
    };
    let details = runtime.details.borrow().clone();
    if let Some(details) = details {
        details.update(&panel);
        if entered_privacy {
            details.flush_redraw();
        }
    }
    if let Some(client) = runtime.settings_window.borrow_mut().as_mut() {
        client.update(&panel, &settings, refresh_seconds);
    }
    let quiet = settings.alerts.quiet_hours.enabled
        && settings
            .alerts
            .quiet_hours
            .contains(agentmochi_core::settings::local_minute_of_day());
    if let Some(window) = runtime.character.borrow().clone() {
        window.reconcile(&settings.alerts, quiet || entered_privacy, |e| {
            alerts::enabled(&panel, e)
        });
    }
    if quiet || entered_privacy || !settings.alerts.toast_enabled {
        runtime.notices.take();
    }
    runtime.private.set(settings.privacy);
    if !quiet && (!ui_events.is_empty() || !runtime.notices.borrow().is_empty()) {
        handle_ui_events(runtime, &settings, &panel, ui_events);
    }
}

fn ensure_character(runtime: &TrayRuntime) -> Option<Rc<character_window::CharacterWindow>> {
    if let Some(window) = runtime.character.borrow().clone() {
        return Some(window);
    }
    let created =
        character_window::CharacterWindow::create(runtime.hwnd, Rc::clone(&runtime.requests))?;
    runtime.character.borrow_mut().replace(Rc::clone(&created));
    Some(created)
}

fn handle_ui_events(
    runtime: &TrayRuntime,
    settings: &agentmochi_core::settings::Settings,
    panel: &Panel,
    changes: Vec<(std::time::Instant, AlertChange)>,
) {
    // Recheck the snapshot before delivery: an account may just have been disabled.
    let mut notices = runtime.notices.take();
    let active = runtime.character.borrow().clone();
    if active.as_ref().is_none_or(|w| !w.active_alert())
        && notices.is_empty()
        && changes
            .iter()
            .all(|(_, change)| matches!(change, AlertChange::Clear(..)))
    {
        return;
    }
    if (!settings.alerts.toast_enabled && !settings.alerts.character_enabled)
        || active.as_deref().map_or_else(
            character_window::blocked,
            character_window::CharacterWindow::dismiss_if_blocked,
        )
    {
        return;
    }
    notices.retain_enabled(panel);
    let started = std::time::Instant::now();
    notices.route(
        settings,
        changes,
        started,
        active.as_ref().and_then(|w| w.last_suppression()),
        |change| match change {
            AlertChange::Show(event) => {
                !alerts::enabled(panel, event)
                    || active.as_ref().is_some_and(|w| w.reconcile_event(event))
            }
            AlertChange::Clear(provider, id) => {
                if let Some(window) = &active {
                    window.dismiss_account(*provider, *id);
                }
                true
            }
        },
        |event| ensure_character(runtime).is_some_and(|w| w.play(event, settings.alerts.position)),
    );
    // A sprite load or first paint can span a transition into Do Not Disturb.
    let interrupted = |window: Option<&character_window::CharacterWindow>| {
        runtime.destroyed.get()
            || window
                .and_then(|w| w.last_suppression())
                .is_some_and(|at| at >= started)
    };
    let window = runtime.character.borrow().clone();
    if notices.is_empty() || interrupted(window.as_deref()) {
        return;
    }
    if window.is_some_and(|w| w.active_alert()) {
        runtime.notices.replace(notices);
        return;
    }
    use agentmochi_core::scheduler::{Clock, SystemClock};
    while let Some((event, more)) = notices.batch(SystemClock.now_unix())
        && let Some(window) = ensure_character(runtime)
    {
        let reset = event.reset_at_unix;
        if window.notify(event, more, settings.alerts.position)
            || interrupted(Some(&window))
            || reset.is_none_or(|deadline| deadline > SystemClock.now_unix())
        {
            break;
        }
    }
}

/// 取出并处理界面请求；Win32 调用期间不持有队列借用。
fn apply_requests(runtime: &TrayRuntime) {
    let batch: Vec<Request> = match runtime.requests.try_borrow_mut() {
        Ok(mut queue) => std::mem::take(&mut *queue),
        Err(_) => return,
    };
    for request in batch {
        if runtime.destroyed.get() || runtime.released.get() {
            return;
        }
        apply_request(runtime, request);
    }
}

// TrackPopupMenuEx runs a nested loop which can receive a settings save.
// Never leave a live command based on a superseded privacy checkmark.
fn cancel_privacy_menu(runtime: &TrayRuntime) {
    if let MenuState::Open(Some(_)) = runtime.menu.get() {
        runtime.menu.set(MenuState::Open(None));
        unsafe { EndMenu() };
    }
}

fn dispatch(runtime: &TrayRuntime, action: Action) -> bool {
    let edits_privacy = action.edits_privacy();
    let accepted = runtime.background.try_borrow().is_ok_and(|background| {
        background
            .as_ref()
            .is_some_and(|service| service.dispatch(action))
    });
    if accepted && edits_privacy {
        cancel_privacy_menu(runtime);
    }
    accepted
}

fn apply_request(runtime: &TrayRuntime, request: Request) {
    match request {
        Request::Action(action) => {
            let muted = match &action {
                Action::MuteAlerts {
                    provider,
                    account_id,
                    ..
                } => Some((*provider, *account_id)),
                _ => None,
            };
            let accepted = (!matches!(&action, Action::Refresh(_))
                || menu_privacy(runtime) == Some(false))
                && dispatch(runtime, action);
            if accepted && let Some((provider, id)) = muted {
                runtime.notices.borrow_mut().dismiss(provider, id);
                let window = runtime.character.borrow().clone();
                if let Some(window) = window {
                    window.dismiss_account(provider, id);
                }
            }
            refresh_summary(runtime, Refresh::Poll);
            let details = runtime.details.borrow().clone();
            if let Some(details) = details {
                details.action_result(accepted);
            }
        }
        Request::Open(view) => open_details(runtime, view, None),
        Request::OpenForRefresh => {
            open_details(runtime, View::All, Some("选择账号后点击“刷新账号”。"))
        }
        Request::OpenSettings => open_settings(runtime, settings_host::Page::General),
        Request::OpenAccounts => open_settings(runtime, settings_host::Page::Add),
        Request::OpenConnection(id) => open_settings(runtime, settings_host::Page::Connection(id)),
        Request::OpenRelay(id) => open_settings(runtime, settings_host::Page::Relay(id)),
        Request::Preview(preview) => {
            let en = preview.language.is_en();
            let error = if crate::desktop_dnd() || crate::desktop_fullscreen() {
                if en {
                    "Preview paused in full screen or Do Not Disturb."
                } else {
                    "全屏或勿扰期间暂停预览。"
                }
            } else if ensure_character(runtime).is_some_and(|w| w.preview(preview)) {
                return;
            } else if en {
                "Preview unavailable. Wait for active alerts to finish or check the skin."
            } else {
                "无法预览。请等待当前提醒结束，或检查皮肤文件。"
            };
            if let Some(client) = runtime.settings_window.borrow().as_ref() {
                client.error(error.into());
            }
        }
        Request::SaveSettings(form) => save_settings(runtime, *form),
        Request::Dashboard(id) => open_dashboard_at(runtime, Some(id)),
        Request::Relayout => refresh_summary(runtime, Refresh::Relayout),
    }
}

fn settings_events(runtime: &TrayRuntime) {
    use settings_host::Reply;
    loop {
        let next = runtime
            .settings_window
            .borrow()
            .as_ref()
            .map(|c| c.replies.try_recv());
        match next {
            None | Some(Err(std::sync::mpsc::TryRecvError::Empty)) => break,
            Some(Err(_)) => {
                runtime.settings_window.borrow_mut().take();
                settings_unavailable(runtime);
                break;
            }
            Some(Ok(Reply::Closed)) => {
                runtime.settings_window.borrow_mut().take();
                break;
            }
            Some(Ok(Reply::Save(form))) if form.validate() => save_settings(runtime, *form),
            Some(Ok(Reply::PrivacyApplied(enabled))) => {
                if let Some(client) = runtime.settings_window.borrow_mut().as_mut() {
                    client.acknowledge_privacy(enabled);
                }
                if enabled != runtime.private.get() {
                    refresh_summary(runtime, Refresh::Poll);
                }
            }
            Some(Ok(Reply::InstallerReady)) => {
                // Normal shutdown closes the editor pipe and flushes the monitor.
                request_destroy(runtime);
                break;
            }
            Some(Ok(Reply::Created)) => {
                if let Some(bg) = runtime.background.borrow().as_ref() {
                    bg.accounts_changed();
                }
            }
            Some(Ok(Reply::Session(reading))) => {
                if let Some(bg) = runtime.background.borrow().as_ref() {
                    bg.session_reading(&reading);
                }
            }
            Some(Ok(Reply::Details(id))) if id != 0 => {
                open_details(runtime, View::Account(id), None)
            }
            Some(Ok(Reply::Preview(preview))) => {
                apply_request(runtime, Request::Preview(preview));
            }
            _ => {}
        }
    }
}
fn open_settings(runtime: &TrayRuntime, page: settings_host::Page) {
    settings_events(runtime);
    if runtime
        .settings_window
        .borrow_mut()
        .as_mut()
        .is_some_and(|c| c.recall(page))
    {
        return;
    }
    let crate::TraySnapshot {
        panel,
        settings,
        refresh_seconds,
    } = match runtime.background.try_borrow() {
        Ok(background) => match background.as_ref() {
            Some(service) => service.snapshot(),
            None => return,
        },
        Err(_) => return,
    };
    let view = autostart::view(&HkcuRun, &runtime.exe);
    let mut runtime_settings = settings.clone();
    runtime_settings.autostart = matches!(view.state, AutostartState::Enabled);
    let form = agentmochi_core::settings::SettingsForm::from_parts(
        &runtime_settings,
        &panel.preferences,
        refresh_seconds,
    );
    match settings_host::Client::start(&runtime.exe, runtime.hwnd, form, &panel, page) {
        Ok(client) => {
            runtime.settings_window.replace(Some(client));
        }
        Err(_) => settings_unavailable(runtime),
    }
}

fn settings_unavailable(runtime: &TrayRuntime) {
    let language = runtime
        .background
        .try_borrow()
        .ok()
        .and_then(|bg| bg.as_ref().map(|service| service.settings().language))
        .unwrap_or_default();
    show_information(information_window(runtime), || Information {
        language,
        title: localized(language, "设置窗口不可用", "Settings unavailable"),
        message: localized(
            language,
            "请重新打开设置。如果仍然无法打开，请退出 AgentMochi 后重试，或检查程序文件是否完整。",
            "Open Settings again. If the problem continues, restart AgentMochi or check that the application files are intact.",
        ),
    });
}

fn save_settings(runtime: &TrayRuntime, mut form: agentmochi_core::settings::SettingsForm) {
    let view = autostart::view(&HkcuRun, &runtime.exe);
    let current_enabled = matches!(view.state, AutostartState::Enabled);
    if form.autostart != current_enabled {
        match autostart::set(&HkcuRun, &runtime.exe, form.autostart) {
            Ok(state) => {
                form.autostart = matches!(state, AutostartState::Enabled);
            }
            Err(error) => {
                if let Some(client) = runtime.settings_window.borrow().as_ref() {
                    client.error(error.to_string());
                }
                return;
            }
        }
    }
    if let Some(client) = runtime.settings_window.borrow_mut().as_mut() {
        client.expect_save(form.clone());
    }
    let accepted = dispatch(runtime, Action::ApplySettings(Box::new(form)));
    if !accepted && let Some(client) = runtime.settings_window.borrow().as_ref() {
        client.error("设置队列暂时繁忙，请稍后重试。".to_owned());
    }
}

/// 按需创建明细窗并显示指定视图；失败时静默退回托盘。
fn open_details(runtime: &TrayRuntime, view: View, hint: Option<&str>) {
    let existing = runtime.details.borrow().clone();
    let details = match existing {
        Some(details) => details,
        None => match details::Details::create(runtime.hwnd, Rc::clone(&runtime.requests)) {
            Some(created) => {
                runtime.details.borrow_mut().replace(Rc::clone(&created));
                created
            }
            None => return,
        },
    };
    let panel = match runtime.background.try_borrow() {
        Ok(background) => match background.as_ref() {
            Some(service) => service.panel(),
            None => Panel::default(),
        },
        Err(_) => return,
    };
    details.show(view, hint, &panel);
}

fn open_dashboard(runtime: &TrayRuntime) {
    let current = runtime.ball_state.borrow().as_ref().and_then(|s| s.account);
    open_dashboard_at(runtime, current.filter(|_| !runtime.shell_hidden.get()));
}

fn open_dashboard_at(runtime: &TrayRuntime, account: Option<u64>) {
    // Keyboard and second-instance activation need not move the pointer.
    dismiss_tooltip(runtime);
    let snapshot = runtime
        .background
        .borrow()
        .as_ref()
        .and_then(|b| Some((b.panel(), b.dashboard_loader()?)));
    if let Some((panel, load)) = snapshot {
        let account = account.filter(|id| {
            panel
                .rows
                .iter()
                .any(|r| r.account.enabled && r.account.id == *id)
        });
        if account.is_some_and(|id| crate::dashboard::switch_from_taskbar(runtime.hwnd, id))
            || crate::dashboard::show(
                runtime.hwnd,
                runtime.requests.clone(),
                load,
                account.or_else(|| panel.account_at(0)),
                panel.language == Language::EnUs,
                panel.rows.is_empty(),
            )
        {
            return;
        }
    }
    open_details(runtime, View::All, None);
}

// Keep the registration ready in case taskbar embedding becomes unavailable.
fn hide_shell(runtime: &TrayRuntime) -> bool {
    if runtime.shell_hidden.get() {
        return true;
    }
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: runtime.hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_STATE,
        dwStateMask: NIS_HIDDEN,
        dwState: NIS_HIDDEN,
        ..Default::default()
    };
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
        return false;
    }
    runtime.shell_hidden.set(true);
    shell_input(runtime, Input::Leave);
    true
}

fn dismiss_tooltip(runtime: &TrayRuntime) {
    if runtime.shell_hover.get() != Hover::Idle {
        runtime.shell_hover.set(Hover::Dismissed);
    }
    let overlay = runtime.overlay.borrow().clone();
    if let Some(window) = overlay {
        window.dismiss_tooltip();
    }
}

fn shell_input(runtime: &TrayRuntime, input: Input) {
    // Legacy callbacks lack a leave event. A preview always needs a watchdog.
    if matches!(input, Input::Track | Input::Preview) && !arm_summary_timer(runtime) {
        return;
    }
    let previous = runtime.shell_hover.get();
    let next = previous.advance(input);
    runtime.shell_hover.set(next);
    match input {
        Input::Leave if previous == Hover::Preview => dismiss_tooltip(runtime),
        Input::Open => open_dashboard(runtime),
        Input::Menu => show_menu(runtime, true),
        Input::Preview if next == Hover::Preview && previous != next => {
            refresh_summary(runtime, Refresh::Relayout);
        }
        _ => {}
    }
}

#[derive(Debug, PartialEq, Eq)]
struct BallState {
    face: Face,
    account: Option<u64>,
}

impl BallState {
    fn new(panel: &Panel, page: usize, light: bool) -> Self {
        let face = Face::at(panel, page, light);
        Self {
            account: panel.account_at(page).filter(|_| face.is_provider()),
            face,
        }
    }

    fn changes(&self, previous: Option<&Self>, hidden: bool) -> u32 {
        let mut flags = if hidden { NIF_STATE } else { 0 };
        if previous.is_none_or(|p| p.face != self.face) {
            flags |= NIF_ICON;
        }
        flags
    }
}

fn update_ball(runtime: &TrayRuntime, state: BallState) -> bool {
    let shows_account = state.account.is_some();
    let flags = state.changes(
        runtime.ball_state.borrow().as_ref(),
        runtime.shell_hidden.get(),
    );
    if flags == 0 {
        // Account identity can change without changing the icon pixels.
        runtime.ball_state.replace(Some(state));
        return shows_account;
    }
    // Publish icon and visibility in ONE Shell update. In particular,
    // never show the old brand first and then replace it with a provider.
    let mut handle = runtime.ball_icon.get();
    let changed = flags & NIF_ICON != 0;
    if changed {
        let Ok(next) = create_pixels(state.face.pixels(icon::ICON_SIZE, false)) else {
            // Retain access to the generic tray even if allocating a new icon fails.
            let _ = generic_shell(runtime, NIM_MODIFY, false);
            return false;
        };
        handle = next;
    }
    let mut data = notify_data(runtime.hwnd, handle);
    data.uFlags = flags;
    data.dwStateMask = NIS_HIDDEN;
    data.dwState = 0;
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
        if changed {
            unsafe {
                DestroyIcon(handle);
            }
        }
        return false;
    }
    runtime.shell_hidden.set(false);
    if changed {
        let old = runtime.ball_icon.replace(handle);
        if !old.is_null() {
            unsafe {
                DestroyIcon(old);
            }
        }
    }
    runtime.ball_state.replace(Some(state));
    shows_account
}

fn detach_console(runtime: &TrayRuntime) {
    if !runtime.console_detached.get() {
        // 只解除本进程与控制台的关联；不调用 ShowWindow(SW_HIDE)，父终端保持可见。
        unsafe { FreeConsole() };
        runtime.console_detached.set(true);
    }
}

fn arm_timer(runtime: &TrayRuntime) -> bool {
    if runtime.timer_armed.get() {
        return true;
    }
    let timer = unsafe { SetTimer(runtime.hwnd, TIMER_ID, RETRY_INTERVAL_MS, None) };
    if timer == 0 {
        false
    } else {
        runtime.timer_armed.set(true);
        true
    }
}

fn disarm_timer(runtime: &TrayRuntime) {
    if runtime.timer_armed.replace(false) {
        unsafe { KillTimer(runtime.hwnd, TIMER_ID) };
    }
}

fn request_destroy(runtime: &TrayRuntime) {
    if runtime.destroyed.get() {
        return;
    }
    if unsafe { DestroyWindow(runtime.hwnd) } == 0 {
        runtime.destroyed.set(true);
        unsafe { PostQuitMessage(runtime.exit_code.get()) };
    }
}

fn release_resources(runtime: &TrayRuntime) {
    if runtime.released.replace(true) {
        return;
    }
    let hwnd = runtime.hwnd;
    // 先清除 userdata，确保随后 DestroyWindow 触发的 WM_DESTROY 不再访问运行时。
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
    stop_background(runtime);
    disarm_timer(runtime);
    disarm_summary_timer(runtime);
    let overlay = runtime.overlay.borrow_mut().take();
    if let Some(window) = overlay {
        window.destroy();
    }
    let details = runtime.details.borrow_mut().take();
    if let Some(details) = details {
        details.destroy();
    }
    let information = runtime.information.borrow_mut().take();
    if let Some(window) = information {
        window.destroy();
    }
    runtime.settings_window.borrow_mut().take();
    let character = runtime.character.borrow_mut().take();
    if let Some(window) = character {
        window.destroy();
    }
    let mut lifecycle = runtime.lifecycle.get();
    lifecycle.remove(|| unsafe { shell_delete(hwnd) });
    runtime.lifecycle.set(lifecycle);
    let ball = runtime.ball_icon.replace(null_mut());
    if !ball.is_null() {
        unsafe {
            DestroyIcon(ball);
        }
    }
    let hicon = runtime.icon.replace(null_mut());
    if !hicon.is_null() {
        unsafe { DestroyIcon(hicon) };
    }
}

fn handle_timer(runtime: &TrayRuntime) {
    match retry_lifecycle(runtime) {
        EnsureOutcome::Visible => {
            disarm_timer(runtime);
            detach_console(runtime);
            start_background(runtime);
            start_overlay(runtime);
        }
        EnsureOutcome::RetryPending => {}
        EnsureOutcome::Failed => {
            disarm_timer(runtime);
            runtime.exit_code.set(1);
            request_destroy(runtime);
        }
        EnsureOutcome::Updated | EnsureOutcome::Noop => {}
    }
}

fn handle_taskbar_created(runtime: &TrayRuntime) {
    shell_input(runtime, Input::Leave);
    let window = runtime.overlay.borrow().clone();
    if let Some(window) = window {
        window.reset_child();
    }
    match taskbar_lifecycle(runtime) {
        EnsureOutcome::Visible | EnsureOutcome::Updated => {
            disarm_timer(runtime);
            detach_console(runtime);
            start_background(runtime);
            start_overlay(runtime);
        }
        EnsureOutcome::RetryPending => {
            if !arm_timer(runtime) {
                runtime.exit_code.set(1);
                request_destroy(runtime);
            }
        }
        EnsureOutcome::Failed => {
            disarm_timer(runtime);
            runtime.exit_code.set(1);
            request_destroy(runtime);
        }
        EnsureOutcome::Noop => {}
    }
}

fn handle_destroy(runtime: &TrayRuntime) {
    runtime.destroyed.set(true);
    release_resources(runtime);
    unsafe { PostQuitMessage(runtime.exit_code.get()) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayRuntime };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let runtime = unsafe { &*ptr };
    match msg {
        PRIVACY_UPDATED => {
            refresh_summary(runtime, Refresh::Poll);
            0
        }
        FIRST_PANEL => {
            if runtime.summary_timer_armed.get() {
                crate::taskbar::trace("first-panel", None, std::time::Duration::ZERO);
                refresh_summary(runtime, Refresh::FirstPanel);
            }
            0
        }
        FIRST_OPEN => {
            if runtime.summary_timer_armed.get() && overlay::discovery::active(hwnd) {
                crate::taskbar::trace("first-open", None, std::time::Duration::ZERO);
                refresh_summary(runtime, Refresh::FirstOpen);
            }
            0
        }
        GEOMETRY_READY => {
            if runtime.summary_timer_armed.get() {
                refresh_summary(runtime, Refresh::GeometryReady);
            }
            0
        }
        settings_host::MESSAGE => {
            settings_events(runtime);
            0
        }
        ACTIVATE => {
            use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GW_OWNER, GetWindow};
            unsafe {
                let popup = FindWindowW(wide("AgentMochiDashboard").as_ptr(), null());
                if !popup.is_null() && GetWindow(popup, GW_OWNER) == hwnd {
                    SetForegroundWindow(popup);
                } else {
                    open_dashboard(runtime);
                }
            }
            0
        }
        WM_TIMER => {
            match wparam {
                SUMMARY_TIMER_ID => {
                    apply_requests(runtime);
                    refresh_summary(runtime, Refresh::Poll);
                }
                _ => handle_timer(runtime),
            }
            0
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            if msg == WM_DISPLAYCHANGE {
                let window = runtime.overlay.borrow().clone();
                if let Some(window) = window {
                    window.reset_child();
                }
            }
            // 任务栏收展由父窗口处理。显示环境变化时重新验证空位。
            refresh_summary(runtime, Refresh::Poll);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            request_destroy(runtime);
            0
        }
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            if wparam != 0 {
                request_destroy(runtime);
            }
            0
        }
        WM_DESTROY => {
            handle_destroy(runtime);
            0
        }
        INDICATOR_CLICK => {
            match lparam as u32 {
                WM_LBUTTONUP => open_dashboard(runtime),
                WM_RBUTTONUP => show_menu(runtime, false),
                _ => {}
            }
            0
        }
        CALLBACK_MESSAGE => {
            if !runtime.shell_hidden.get()
                && let Some(input) =
                    notification_area::input(runtime.rich_callbacks.get(), wparam, lparam)
            {
                shell_input(runtime, input);
            }
            0
        }
        REQUEST_MESSAGE => {
            apply_requests(runtime);
            0
        }
        _ if runtime.taskbar_created_msg != 0 && msg == runtime.taskbar_created_msg => {
            handle_taskbar_created(runtime);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn append_menu(menu: HMENU, flags: u32, id: u32, label: &str) {
    let label = wide(label);
    unsafe {
        AppendMenuW(menu, flags, id as usize, label.as_ptr());
    }
}

fn information_window(runtime: &TrayRuntime) -> Option<Rc<Window<Information>>> {
    if runtime.destroyed.get() {
        return None;
    }
    if let Some(window) = runtime.information.borrow().clone() {
        return Some(window);
    }
    let window = Window::build(
        runtime.hwnd,
        Rc::clone(&runtime.requests),
        Information::default(),
    )?;
    if runtime.destroyed.get() {
        window.destroy();
        return None;
    }
    runtime.information.replace(Some(window.clone()));
    Some(window)
}

// In particular, don't edit the startup entry unless its result can be displayed.
fn show_information(window: Option<Rc<Window<Information>>>, make: impl FnOnce() -> Information) {
    if let Some(window) = window {
        window.state.replace(make());
        window.open();
    }
}

#[cfg(test)]
fn about_text() -> String {
    about_text_for(Language::ZhCn)
}

fn about_text_for(language: Language) -> String {
    let scope = localized(
        language,
        "右键用量图标可管理账号和提醒。\n\n未授权账号不读取凭据、不联网。已授权账号按配置间隔在后台刷新。",
        "Right-click the usage indicator to manage accounts and alerts.\n\nOnly authorized accounts can use credentials or access the network. Monitoring follows your refresh interval.",
    );
    format!("AgentMochi {}\n{scope}", env!("CARGO_PKG_VERSION"))
}

pub(super) fn launch_error(error: &crate::TrayError, language: Language) -> Information {
    use crate::TrayError::*;
    let (title, message) = if language.is_en() {
        let retry = "Make sure the Windows taskbar is ready and open AgentMochi again.";
        let msg = match error {
            Unsupported => "This system does not support the Windows notification area.".to_owned(),
            Executable => "Check the location of the program and try again.".to_owned(),
            ShellNotReady => retry.to_owned(),
            Instance(code) | Module(code) | Class(code) | Window(code) | Icon(code)
            | Message(code) | MessageLoop(code) => format!("Windows error {code}. {retry}"),
        };
        ("Could not start", msg)
    } else {
        (
            "启动失败",
            format!("{error}。请确认 Windows 任务栏已就绪后重新打开。"),
        )
    };
    Information {
        language,
        title: title.into(),
        message,
    }
}

fn startup_result(
    language: Language,
    result: Result<AutostartState, AutostartError>,
) -> Information {
    let message = match result {
        Ok(AutostartState::Enabled) => localized(
            language,
            "下次登录 Windows 时，AgentMochi 会自动启动。",
            "AgentMochi will open the next time you sign in to Windows.",
        ),
        Ok(AutostartState::Disabled) => localized(
            language,
            "已关闭自动启动。你仍可手动打开 AgentMochi。",
            "Automatic startup is off. You can still open AgentMochi manually.",
        ),
        Ok(AutostartState::Foreign | AutostartState::Unreadable(AutostartError::Conflict))
        | Err(AutostartError::Conflict) => localized(
            language,
            "已有启动项指向另一个程序。为保留原设置，未更改该启动项。请检查是否还安装了另一份 AgentMochi。",
            "A startup entry points to another program. It was left unchanged. Check for another copy of AgentMochi.",
        ),
        Ok(AutostartState::Unreadable(err)) | Err(err) => match err {
            AutostartError::Read(code)
            | AutostartError::Write(code)
            | AutostartError::Delete(code) => {
                if language.is_en() {
                    format!("Windows error {code}. Check your account permissions and try again.")
                } else {
                    format!("{err}。请检查当前 Windows 账号的权限后重试。")
                }
            }
            _ if language.is_en() => "Check the location of the application and try again.".into(),
            _ => format!("{err}。请将程序移到较短的本地路径后重试。"),
        },
    };
    Information {
        language,
        title: localized(language, menu::AUTOSTART_LABEL, "Launch at sign-in"),
        message,
    }
}

fn confirmed_privacy(
    saved: Option<bool>,
    applied: bool,
    refreshing: bool,
    editor_ready: bool,
) -> Option<bool> {
    saved.filter(|value| *value == applied && !refreshing && editor_ready)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuState {
    Closed,
    /// Only a command with an unchanged, confirmed privacy value is actionable.
    Open(Option<bool>),
}

fn menu_privacy(runtime: &TrayRuntime) -> Option<bool> {
    let saved = runtime
        .background
        .try_borrow()
        .ok()?
        .as_ref()?
        .menu_privacy();
    let applied = runtime.private.get();
    let editor_ready = runtime.settings_window.try_borrow().is_ok_and(|slot| {
        slot.as_ref()
            .is_none_or(|client| client.privacy_applied(applied))
    });
    confirmed_privacy(saved, applied, runtime.refreshing.get(), editor_ready)
}

fn menu_position(hwnd: HWND, from_shell: bool) -> POINT {
    let mut point = POINT::default();
    unsafe {
        GetCursorPos(&mut point);
    }
    // Shift+F10 can arrive with the pointer on another monitor.
    if from_shell
        && let Some(rect) = notification_area::bounds(hwnd)
        && !rect.contains_point(point.x, point.y)
    {
        point = POINT {
            x: rect.left,
            y: rect.top,
        };
    }
    point
}

fn show_menu(runtime: &TrayRuntime, from_shell: bool) {
    if runtime.menu.get() != MenuState::Closed {
        return;
    }
    dismiss_tooltip(runtime);
    if !runtime.summary_timer_armed.get() {
        arm_summary_timer(runtime);
        refresh_summary(runtime, Refresh::Poll);
    }
    let hwnd = runtime.hwnd;
    let point = menu_position(hwnd, from_shell);
    unsafe { SetForegroundWindow(hwnd) };
    if runtime.destroyed.get() {
        return;
    }
    let exe = runtime.exe.clone();
    let view = autostart::view(&HkcuRun, &exe);
    let panel = runtime
        .background
        .try_borrow()
        .ok()
        .and_then(|bg| bg.as_ref().map(|s| s.panel()))
        .unwrap_or_default();
    let private = menu_privacy(runtime);
    let language = panel.language;
    let model = menu::model_for(&view, &panel, language);
    let hmenu = unsafe { CreatePopupMenu() };
    if hmenu.is_null() {
        return;
    }
    unsafe {
        append_menu(hmenu, MF_STRING, ID_SHOW, model.visible_label);
        append_menu(hmenu, MF_STRING, ID_REFRESH_PICK, model.refresh);
        append_menu(hmenu, MF_STRING, ID_OVERVIEW, model.overview);
        append_menu(hmenu, MF_STRING, ID_SETTINGS, model.settings);
        let flags = MF_STRING
            | match private {
                Some(true) => MF_CHECKED,
                Some(false) => 0,
                None => MF_GRAYED,
            };
        append_menu(hmenu, flags, ID_PRIVACY, model.privacy);
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        append_menu(hmenu, MF_STRING, ID_ABOUT, model.about);
        let flags = if model.autostart_checked {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        append_menu(hmenu, flags, ID_AUTOSTART, &model.autostart_label);
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        append_menu(hmenu, MF_STRING, ID_EXIT, model.exit);
    }
    runtime.menu.set(MenuState::Open(private));
    let command = unsafe {
        TrackPopupMenuEx(
            hmenu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
            point.x,
            point.y,
            hwnd,
            null(),
        )
    } as u32;
    let previous_menu = runtime.menu.replace(MenuState::Closed);
    unsafe {
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(hmenu);
    }
    if runtime.destroyed.get() {
        return;
    }
    if command == 0 && from_shell && !runtime.shell_hidden.get() {
        unsafe { Shell_NotifyIconW(NIM_SETFOCUS, &notify_data(hwnd, null_mut())) };
    }
    match command {
        ID_SHOW => post_request(
            hwnd,
            &runtime.requests,
            Request::Action(Action::Visible(!panel.preferences.visible)),
        ),
        ID_REFRESH_PICK => post_request(hwnd, &runtime.requests, Request::OpenForRefresh),
        ID_PRIVACY => {
            if let MenuState::Open(Some(enabled)) = previous_menu
                && menu_privacy(runtime) == Some(enabled)
            {
                // Mark the write pending before another menu can be opened.
                apply_request(
                    runtime,
                    Request::Action(Action::SetPrivacy {
                        enabled: !enabled,
                        language,
                    }),
                );
            }
        }
        ID_OVERVIEW => open_dashboard(runtime),
        ID_SETTINGS => post_request(hwnd, &runtime.requests, Request::OpenSettings),
        ID_ABOUT => show_information(information_window(runtime), || Information {
            language,
            title: localized(language, "关于", "About"),
            message: about_text_for(language),
        }),
        ID_AUTOSTART => show_information(information_window(runtime), || {
            startup_result(language, autostart::toggle(&HkcuRun, &exe))
        }),
        ID_EXIT => {
            runtime.exit_code.set(0);
            request_destroy(runtime);
        }
        _ => {}
    }
}

#[cfg(test)]
mod desktop_notify;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn checkmark_waits_for_a_saved_and_applied_policy() {
        for enabled in [true, false] {
            assert_eq!(confirmed_privacy(None, enabled, false, true), None);
            assert_eq!(
                confirmed_privacy(Some(enabled), !enabled, false, true),
                None
            );
            assert_eq!(confirmed_privacy(Some(enabled), enabled, true, true), None);
            assert_eq!(
                confirmed_privacy(Some(enabled), enabled, false, false),
                None
            );
            assert_eq!(
                confirmed_privacy(Some(enabled), enabled, false, true),
                Some(enabled)
            );
        }
    }

    #[test]
    fn mutex_name_is_session_local() {
        assert!(INSTANCE_MUTEX.starts_with(r"Local\"));
    }

    #[test]
    fn shared_summary_slot_excludes_another_class_and_legacy_hidden_windows() {
        // The child process simulates a QA executable without registering a
        // visible tray. Exercise both the named mutex and the legacy title.
        const PROBE: &str = "MOCHI_TEST_PARENT_SLOT";
        if let Ok(id) = std::env::var(PROBE) {
            let id: u32 = id.parse().unwrap();
            let name = format!(r"Local\AgentMochi.Slot.Test.{id}");
            assert!(InstanceLock::claim_slot(&name, &format!("Test summary {id}")).is_none());
            return;
        }
        let probe = || {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tray::tests::shared_summary_slot_excludes_another_class_and_legacy_hidden_windows"])
                .env(PROBE, std::process::id().to_string())
                .output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        };
        let name = format!(r"Local\AgentMochi.Slot.Test.{}", std::process::id());
        let title = format!("Test summary {}", std::process::id());
        let owner = InstanceLock::claim_slot(&name, &title).unwrap();
        assert!(InstanceLock::claim_slot(&name, "Other class title").is_none());
        probe();
        drop(owner);
        let old = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                windows_sys::core::w!("STATIC"),
                wide(&title).as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!old.is_null());
        probe();
        let held = InstanceLock::claim_slot(&name, &title);
        unsafe {
            DestroyWindow(old);
        }
        assert!(held.is_none());
        assert!(InstanceLock::claim_slot(&name, &title).is_some());
    }

    #[test]
    fn instance_lock_allows_one_owner_and_releases_on_drop() {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            r"Local\AgentMochi.Tray.Test.{}.{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let first = InstanceLock::acquire(&name).unwrap();
        assert!(first.is_some());
        let second = InstanceLock::acquire(&name).unwrap();
        assert!(second.is_none());
        drop(first);
        let third = InstanceLock::acquire(&name).unwrap();
        assert!(third.is_some());
    }

    #[test]
    fn fallback_combines_reveal_with_identity_and_never_resets_on_tooltip_changes() {
        use agentmochi_core::summary::{SummaryMode, Tone};
        let mut panel = Panel::default();
        panel.preferences.mode = SummaryMode::Ball;
        panel.summary.visible = true;
        let empty = BallState::new(&panel, 0, true);
        assert_eq!(empty.account, None);
        panel.indicators.push(crate::Indicator {
            account_id: 3,
            ..Default::default()
        });
        panel.summary.cells.push(agentmochi_core::summary::Cell {
            mark: "CL".into(),
            text: "42%".into(),
            percent: Some(42),
            tone: Tone::Green,
        });
        let shown = BallState::new(&panel, 0, true);
        assert_eq!(shown.account, Some(3));
        assert_eq!(shown.changes(None, true), NIF_ICON | NIF_STATE);
        assert_eq!(shown.changes(Some(&empty), true), NIF_ICON | NIF_STATE);
        assert_eq!(shown.changes(Some(&shown), false), 0);
        assert_eq!(shown.changes(Some(&shown), true), NIF_STATE);
        panel.indicators[0].account_id = 4;
        let tick = BallState::new(&panel, 0, true);
        assert_eq!(tick.account, Some(4));
        assert_eq!(tick.changes(Some(&shown), false), 0);
        panel.preferences.visible = false;
        let private = BallState::new(&panel, 0, true);
        assert_eq!(private, empty);
        assert_eq!(private.changes(Some(&shown), true), NIF_ICON | NIF_STATE);
    }

    #[test]
    fn shell_payload_has_no_native_popup_or_readings() {
        let data = notify_data(null_mut(), null_mut());
        assert_eq!(
            data.uFlags & (NIF_TIP | windows_sys::Win32::UI::Shell::NIF_SHOWTIP),
            0
        );
        assert_eq!(data.szTip, [0; 128]);
        let mut tip = [1u16; 4];
        copy_wide_fixed(&mut tip, "abcdefgh");
        assert_eq!(tip, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        let mut full = [0u16; 128];
        copy_wide_fixed(&mut full, TOOLTIP);
        let units: Vec<u16> = full.iter().copied().take_while(|unit| *unit != 0).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), TOOLTIP);
    }

    #[test]
    fn feedback_creation_failure_never_runs_the_operation() {
        show_information(None, || panic!("cannot toggle startup without a window"));
    }

    #[test]
    fn feedback_uses_saved_language_and_leaves_conflicting_login_items_alone() {
        for language in [Language::EnUs, Language::ZhCn] {
            let on = startup_result(language, Ok(AutostartState::Enabled));
            let off = startup_result(language, Ok(AutostartState::Disabled));
            assert_ne!(on.message, off.message);
            let conflict = startup_result(language, Err(AutostartError::Conflict));
            assert!(conflict.message.contains(if language.is_en() {
                "unchanged"
            } else {
                "未更改"
            }));
            assert!(!conflict.message.contains("HKCU"));
            let denied = startup_result(language, Err(AutostartError::Write(5)));
            assert!(denied.message.contains('5'));
            assert!(denied.message.contains(if language.is_en() {
                "permissions"
            } else {
                "权限"
            }));
            let path = startup_result(language, Err(AutostartError::InvalidPath));
            assert!(path.message.contains(if language.is_en() {
                "location"
            } else {
                "路径后重试"
            }));
            assert_eq!(denied.language, language);
        }
    }

    #[test]
    fn about_text_shows_current_version_and_scope_without_openspec_id() {
        let text = about_text();
        assert!(text.contains(concat!("AgentMochi ", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains("未授权账号不读取凭据、不联网"));
        assert!(text.contains("已授权账号"));
        assert!(text.contains("按配置间隔"));
        assert!(!text.contains("OpenSpec"));
    }
}
