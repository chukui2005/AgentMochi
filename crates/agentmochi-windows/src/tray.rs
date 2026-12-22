//! 原生 Win32 托盘宿主：隐藏顶层窗口、单实例互斥、图标、右键菜单与退出清理。
//!
//! 窗口过程只通过共享引用和 `Cell` 修改状态，不保留 `&mut`；
//! `DestroyWindow`、`TrackPopupMenuEx`、`MessageBoxW` 等可能重入的调用不会造成重叠借用。

use crate::{
    Action, Panel, TrayBackground, TrayError, UiEvent,
    autostart::{self, AutostartError, AutostartState, HkcuRun},
    character_window, details, icon,
    interact::{Request, View},
    lifecycle::{EnsureOutcome, TrayLifecycle},
    menu, overlay, settings_window, wide,
};
use agentmochi_core::settings::{Language, localized};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    path::{Path, PathBuf},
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
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO,
            NIIF_RESPECT_QUIET_TIME, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
            GetMessageW, GetWindowLongPtrW, HICON, HMENU, ICONINFO, KillTimer, MB_ICONINFORMATION,
            MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING,
            MSG, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
            SetForegroundWindow, SetTimer, SetWindowLongPtrW, TPM_LEFTALIGN, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CLOSE,
            WM_DESTROY, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP,
            WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
        },
    },
};

const CLASS_NAME: &str = "AgentMochiTrayWindow";
const WINDOW_TITLE: &str = "AgentMochi Tray";
/// `Local\` 命名空间按登录会话隔离。
const INSTANCE_MUTEX: &str = r"Local\AgentMochi.Tray";
const TRAY_ICON_ID: u32 = 1;
pub(crate) const CALLBACK_MESSAGE: u32 = WM_APP + 1;
const TIMER_ID: usize = 1;
const RETRY_INTERVAL_MS: u32 = 500;
const MAX_SHELL_ATTEMPTS: u32 = 20;
const TOOLTIP: &str = "AgentMochi（麻薯）";
const TOOLTIP_FALLBACK: &str = "AgentMochi（麻薯）· 任务栏摘要暂不可用";
const SUMMARY_TIMER_ID: usize = 2;
const SUMMARY_POLL_MS: u32 = 500;
const ID_ABOUT: u32 = 1;
const ID_AUTOSTART: u32 = 2;
const ID_EXIT: u32 = 3;
const ID_SHOW: u32 = 4;
const ID_OVERVIEW: u32 = 5;
const ID_REFRESH_PICK: u32 = 6;
const ID_SETTINGS: u32 = 7;
const ID_MODE_BASE: u32 = 200;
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
pub fn run(
    background: Option<Box<dyn TrayBackground>>,
    interactive: bool,
) -> Result<(), TrayError> {
    // 每屏 DPI 感知让摘要窗按主屏缩放定位和绘制；清单已设置时忽略失败。
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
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
        ball_icon: Cell::new(null_mut()),
        ball_state: RefCell::new(None),
        lifecycle: Cell::new(TrayLifecycle::new(MAX_SHELL_ATTEMPTS)),
        taskbar_created_msg,
        callback_msg: CALLBACK_MESSAGE,
        timer_armed: Cell::new(false),
        summary_timer_armed: Cell::new(false),
        console_detached: Cell::new(false),
        exit_code: Cell::new(0),
        destroyed: Cell::new(false),
        released: Cell::new(false),
        hint: Cell::new(false),
        overlay: RefCell::new(summary_window),
        details: RefCell::new(None),
        settings_window: RefCell::new(None),
        character: RefCell::new(None),
        requests,
        background: RefCell::new(background),
        background_started: Cell::new(false),
        exe,
    });
    let runtime_ptr = runtime.as_ref() as *const TrayRuntime;
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, runtime_ptr as isize) };

    match start_lifecycle(&runtime, hwnd, hicon) {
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

struct InstanceLock {
    handle: HANDLE,
}

impl InstanceLock {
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
    ball_icon: Cell<HICON>,
    ball_state: RefCell<Option<(Option<agentmochi_core::summary::Cell>, String)>>,
    lifecycle: Cell<TrayLifecycle>,
    taskbar_created_msg: u32,
    callback_msg: u32,
    timer_armed: Cell<bool>,
    summary_timer_armed: Cell<bool>,
    console_detached: Cell<bool>,
    exit_code: Cell<i32>,
    destroyed: Cell<bool>,
    released: Cell<bool>,
    hint: Cell<bool>,
    overlay: RefCell<Option<Rc<overlay::Overlay>>>,
    details: RefCell<Option<Rc<details::Details>>>,
    settings_window: RefCell<Option<Rc<settings_window::SettingsWindow>>>,
    character: RefCell<Option<Rc<character_window::CharacterWindow>>>,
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
        service.start();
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

fn create_icon() -> Result<HICON, TrayError> {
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

unsafe fn notify_data(hwnd: HWND, hicon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut sz_tip = [0u16; 128];
    copy_wide_fixed(&mut sz_tip, tip);
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: CALLBACK_MESSAGE,
        hIcon: hicon,
        szTip: sz_tip,
        ..Default::default()
    }
}

unsafe fn shell_add(hwnd: HWND, hicon: HICON, tip: &str) -> bool {
    let data = unsafe { notify_data(hwnd, hicon, tip) };
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 }
}

unsafe fn shell_modify(hwnd: HWND, hicon: HICON, tip: &str) -> bool {
    let data = unsafe { notify_data(hwnd, hicon, tip) };
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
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

fn start_lifecycle(runtime: &TrayRuntime, hwnd: HWND, hicon: HICON) -> EnsureOutcome {
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.start(|| unsafe { shell_add(hwnd, hicon, tooltip(false)) });
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn retry_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    runtime.ball_state.replace(None);
    let hwnd = runtime.hwnd;
    let hicon = runtime.icon.get();
    let mut lifecycle = runtime.lifecycle.get();
    let outcome =
        lifecycle.retry(|| unsafe { shell_add(hwnd, hicon, tooltip(runtime.hint.get())) });
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn taskbar_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    runtime.ball_state.replace(None);
    let hwnd = runtime.hwnd;
    let hicon = runtime.icon.get();
    let tip = tooltip(runtime.hint.get());
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.on_taskbar_created(
        || unsafe { shell_modify(hwnd, hicon, tip) },
        || unsafe { shell_add(hwnd, hicon, tip) },
    );
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn tooltip(hint: bool) -> &'static str {
    if hint { TOOLTIP_FALLBACK } else { TOOLTIP }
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
        refresh_summary(runtime);
    }
}

/// 从内存读取最新摘要与面板；只在摘要或位置变化时重绘，避免无谓刷新。
fn refresh_summary(runtime: &TrayRuntime) {
    // 后台任务可能正被 start/stop 借用，此时跳过本次刷新，避免借用冲突。
    // 只读一次 panel，摘要与账号读数来自同一份快照。
    let (panel, settings, ui_events) = match runtime.background.try_borrow() {
        Ok(background) => match background.as_ref() {
            Some(service) => (service.panel(), service.settings(), service.take_events()),
            // 没有注入后台任务时不显示摘要，也不提示。
            None => return,
        },
        Err(_) => return,
    };
    let ball = panel.preferences.mode == agentmochi_core::summary::SummaryMode::Ball
        && panel.preferences.visible;
    let summary = panel.summary.clone();
    // 克隆窗口引用后释放借用，避免 Win32 调用期间仍持有 RefCell 借用。
    let window = runtime.overlay.borrow().clone();
    let hint = match window.as_ref() {
        Some(window) => window.refresh(&summary, &panel),
        // 摘要窗创建失败：有内容可显示时退回托盘提示。
        None => overlay::summary_visible(&summary),
    };
    let details = runtime.details.borrow().clone();
    if let Some(details) = details {
        details.update(&panel, &panel.summary);
    }
    let settings_window = runtime.settings_window.borrow().clone();
    if let Some(window) = settings_window {
        window.update(&panel, &settings);
    }
    if !settings.alerts.character_enabled
        && let Some(window) = runtime.character.borrow().clone()
    {
        window.hide();
    }
    if !ui_events.is_empty() {
        handle_ui_events(runtime, &settings, ui_events);
    }
    set_tray_hint(runtime, hint && !ball);
    update_ball(runtime, ball.then_some(&panel));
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
    events: Vec<UiEvent>,
) {
    if !settings.alerts.toast_enabled && !settings.alerts.character_enabled {
        return;
    }
    // 事件在后台生成时已按抑制条件过滤；展示前再核对一次全屏/勿扰，丢弃但不补发。
    if crate::desktop_fullscreen() || crate::desktop_dnd() {
        return;
    }
    // One window per batch. A subsequent warning must not overwrite an emergency.
    let mut chosen = None;
    for event in events {
        if settings.alerts.toast_enabled {
            let hicon = runtime.icon.get();
            if !hicon.is_null() {
                show_toast(runtime.hwnd, hicon, &event);
            }
        }
        if settings.alerts.character_enabled
            && crate::event_shows_character(event.kind)
            && chosen
                .as_ref()
                .is_none_or(|old: &UiEvent| alert_priority(event.kind) > alert_priority(old.kind))
        {
            chosen = Some(event);
        }
    }
    if let Some(event) = chosen
        && let Some(window) = ensure_character(runtime)
    {
        window.play(event);
    }
}

fn alert_priority(kind: agentmochi_core::alerts::EventKind) -> u8 {
    use agentmochi_core::alerts::EventKind::*;
    match kind {
        Wilted => 3,
        Panic => 2,
        Sleepy => 1,
        Error | Recovered => 0,
    }
}
fn show_toast(hwnd: HWND, hicon: HICON, event: &UiEvent) {
    let mut title = [0u16; 64];
    let mut body = [0u16; 256];
    copy_wide_fixed(&mut title, &event.title);
    copy_wide_fixed(&mut body, &event.body);
    let info_flag = match event.kind {
        agentmochi_core::alerts::EventKind::Error => NIIF_ERROR,
        agentmochi_core::alerts::EventKind::Recovered => NIIF_INFO,
        _ => NIIF_WARNING,
    };
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        // A notification must not replace the live quota icon.
        uFlags: NIF_INFO,
        hIcon: hicon,
        szInfoTitle: title,
        szInfo: body,
        dwInfoFlags: info_flag | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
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

fn apply_request(runtime: &TrayRuntime, request: Request) {
    match request {
        Request::Action(action) => {
            // dispatch 非阻塞；借用失败说明后台正被 start/stop 使用。
            let accepted = match runtime.background.try_borrow() {
                Ok(background) => background
                    .as_ref()
                    .map(|service| service.dispatch(action))
                    .unwrap_or(false),
                Err(_) => false,
            };
            let details = runtime.details.borrow().clone();
            if let Some(details) = details {
                details.set_notice(
                    (!accepted).then(|| "后台服务暂时无法接受该操作，请稍后重试。".to_owned()),
                );
            }
            // 立即读一次面板，让刷新结果的 notice 尽快出现在明细窗。
            refresh_summary(runtime);
        }
        Request::Open(view) => open_details(runtime, view, None),
        Request::OpenForRefresh => {
            open_details(runtime, View::All, Some("选择账号后点击“刷新所选账号”。"))
        }
        Request::OpenSettings => open_settings(runtime),
        Request::SaveSettings(form) => save_settings(runtime, *form),
        Request::Relayout => refresh_summary(runtime),
        Request::Exit => {
            runtime.exit_code.set(0);
            request_destroy(runtime);
        }
    }
}

fn open_settings(runtime: &TrayRuntime) {
    let existing = runtime.settings_window.borrow().clone();
    let window = match existing {
        Some(window) => window,
        None => match settings_window::SettingsWindow::create(
            runtime.hwnd,
            Rc::clone(&runtime.requests),
        ) {
            Some(created) => {
                runtime
                    .settings_window
                    .borrow_mut()
                    .replace(Rc::clone(&created));
                created
            }
            None => return,
        },
    };
    let (panel, settings, refresh_seconds) = match runtime.background.try_borrow() {
        Ok(background) => match background.as_ref() {
            Some(service) => (
                service.panel(),
                service.settings(),
                service.refresh_seconds(),
            ),
            None => return,
        },
        Err(_) => return,
    };
    let view = autostart::view(&HkcuRun, &runtime.exe);
    let mut runtime_settings = settings.clone();
    runtime_settings.autostart = matches!(view.state, AutostartState::Enabled);
    window.show(
        &runtime_settings,
        &panel.preferences,
        refresh_seconds,
        &panel.notice,
    );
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
                let window = runtime.settings_window.borrow().clone();
                if let Some(window) = window {
                    window.set_notice(Some(error.to_string()));
                }
                return;
            }
        }
    }
    let accepted = match runtime.background.try_borrow() {
        Ok(background) => background
            .as_ref()
            .map(|service| service.dispatch(Action::ApplySettings(Box::new(form))))
            .unwrap_or(false),
        Err(_) => false,
    };
    if !accepted {
        let window = runtime.settings_window.borrow().clone();
        if let Some(window) = window {
            window.set_notice(Some("设置队列暂时繁忙，请稍后重试。".to_owned()));
        }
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
    let summary = panel.summary.clone();
    details.show(view, hint, &panel, &summary);
}

fn open_dashboard(runtime: &TrayRuntime) {
    let snapshot = runtime
        .background
        .borrow()
        .as_ref()
        .and_then(|b| Some((b.panel(), b.dashboard_loader()?)));
    if let Some((panel, load)) = snapshot
        && crate::dashboard::show(
            runtime.hwnd,
            runtime.requests.clone(),
            load,
            panel.ball_account,
            panel.language == Language::EnUs,
        )
    {
        return;
    }
    open_details(runtime, View::All, None);
}

fn update_ball(runtime: &TrayRuntime, panel: Option<&Panel>) {
    let state = panel.map(|p| {
        let cell = p.summary.cells.first().cloned();
        let mut tip =
            if let Some(row) = p.rows.iter().find(|r| Some(r.account.id) == p.ball_account) {
                format!(
                    "AgentMochi · {}\n{}  {}\n{}",
                    crate::interact::row_title_for(row, p.language),
                    cell.as_ref().map_or("", |v| &v.text),
                    row.lines.first().map_or("", |s| s.as_str()),
                    row.lines.get(3).map_or("", |s| s.as_str())
                )
            } else {
                TOOLTIP.into()
            };
        let urgent = p.rows.iter().filter(|r| r.urgent).count();
        if urgent > 1 {
            tip.insert_str(
                0,
                &localized(
                    p.language,
                    &format!("{urgent} 个告急 · "),
                    &format!("{urgent} urgent · "),
                ),
            );
        }
        (cell, tip)
    });
    if *runtime.ball_state.borrow() == state {
        return;
    }
    // A countdown or alias can change without changing any icon pixels.
    let cached = runtime.ball_icon.get();
    let same_pixels =
        |cell: &Option<agentmochi_core::summary::Cell>| cell.as_ref().map(|v| (v.percent, v.tone));
    if let Some((cell, tip)) = &state
        && !cached.is_null()
        && runtime
            .ball_state
            .borrow()
            .as_ref()
            .is_some_and(|(old, _)| same_pixels(old) == same_pixels(cell))
    {
        let mut data = unsafe { notify_data(runtime.hwnd, cached, tip) };
        data.uFlags = NIF_TIP;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0 {
            runtime.ball_state.replace(state);
        }
        return;
    }
    let (handle, tip) = if let Some((cell, tip)) = &state {
        let Ok(h) = create_pixels(icon::ball(cell.as_ref())) else {
            return;
        };
        (h, tip.as_str())
    } else {
        (runtime.icon.get(), tooltip(runtime.hint.get()))
    };
    if !unsafe { shell_modify(runtime.hwnd, handle, tip) } {
        if state.is_some() {
            unsafe {
                DestroyIcon(handle);
            }
        }
        return;
    }
    let old = runtime
        .ball_icon
        .replace(if state.is_some() { handle } else { null_mut() });
    if !old.is_null() {
        unsafe {
            DestroyIcon(old);
        }
    }
    runtime.ball_state.replace(state);
}

fn set_tray_hint(runtime: &TrayRuntime, hint: bool) {
    if runtime.hint.replace(hint) == hint {
        return;
    }
    let hicon = runtime.icon.get();
    if !hicon.is_null() {
        let _ = unsafe { shell_modify(runtime.hwnd, hicon, tooltip(hint)) };
    }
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
    let settings_window = runtime.settings_window.borrow_mut().take();
    if let Some(window) = settings_window {
        window.destroy();
    }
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
                    refresh_summary(runtime);
                }
                _ => handle_timer(runtime),
            }
            0
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            // 任务栏移动、自动隐藏或缩放变化后立即重算位置。
            refresh_summary(runtime);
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
        _ => {
            if msg == runtime.callback_msg {
                if (lparam as u32) & 0xffff
                    == windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP
                {
                    open_dashboard(runtime);
                } else if (lparam as u32) & 0xFFFF == WM_RBUTTONUP {
                    show_menu(runtime);
                }
                0
            } else if msg == REQUEST_MESSAGE {
                apply_requests(runtime);
                0
            } else if runtime.taskbar_created_msg != 0 && msg == runtime.taskbar_created_msg {
                handle_taskbar_created(runtime);
                0
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }
}

unsafe fn append_menu(menu: HMENU, flags: u32, id: u32, label: &str) {
    let label = wide(label);
    unsafe {
        AppendMenuW(menu, flags, id as usize, label.as_ptr());
    }
}

fn show_message(hwnd: HWND, title: &str, text: &str, flags: u32) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            hwnd,
            text.as_ptr(),
            title.as_ptr(),
            flags,
        );
    }
}

#[cfg(test)]
fn about_text() -> String {
    about_text_for(Language::ZhCn)
}

fn about_text_for(language: Language) -> String {
    format!(
        "{}\n{}",
        localized(
            language,
            &format!("AgentMochi {}", env!("CARGO_PKG_VERSION")),
            &format!("AgentMochi {}", env!("CARGO_PKG_VERSION"))
        ),
        localized(
            language,
            "Windows 托盘入口。\n当前版本提供托盘图标、关于、设置、登录时自动启动和退出；\n未授权账号不读取凭据、不联网；已授权账号在单实例托盘启动后按配置间隔后台采集。\n\n右键托盘图标可打开菜单。",
            "Windows tray entry.\nThis version provides the tray icon, About, Settings, sign-in startup and Exit.\nUnauthorized accounts never read credentials or access the network; authorized accounts refresh in the background after the single-instance tray starts.\n\nRight-click the tray icon for the menu."
        )
    )
}

fn handle_autostart(hwnd: HWND, exe: &Path) {
    let flags = MB_OK | MB_ICONWARNING | MB_SETFOREGROUND;
    match autostart::toggle(&HkcuRun, exe) {
        Ok(AutostartState::Enabled) => show_message(
            hwnd,
            "登录时自动启动",
            "已开启登录时自动启动。",
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        ),
        Ok(AutostartState::Disabled) => show_message(
            hwnd,
            "登录时自动启动",
            "已关闭登录时自动启动。",
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        ),
        Ok(_) => {}
        Err(AutostartError::Conflict) => show_message(
            hwnd,
            "登录时自动启动",
            &AutostartError::Conflict.to_string(),
            flags,
        ),
        Err(err) => show_message(hwnd, "登录时自动启动", &err.to_string(), flags),
    }
}

fn show_menu(runtime: &TrayRuntime) {
    let hwnd = runtime.hwnd;
    let exe = runtime.exe.clone();
    let view = autostart::view(&HkcuRun, &exe);
    // 面板只读内存；借用失败时按默认偏好显示，不阻塞菜单。
    let panel = match runtime.background.try_borrow() {
        Ok(background) => background
            .as_ref()
            .map(|service| (service.panel(), service.settings().language)),
        Err(_) => None,
    }
    .unwrap_or_else(|| (Panel::default(), Language::ZhCn));
    let (panel, language) = (panel.0, panel.1);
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
        let mode_menu = CreatePopupMenu();
        if !mode_menu.is_null() {
            for (index, mode) in agentmochi_core::summary::SummaryMode::ALL
                .into_iter()
                .enumerate()
            {
                let flags = if model.mode == mode {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                append_menu(
                    mode_menu,
                    flags,
                    ID_MODE_BASE + index as u32,
                    menu::mode_label(language, mode),
                );
            }
            let title = wide(model.mode_title);
            AppendMenuW(
                hmenu,
                MF_POPUP | MF_STRING,
                mode_menu as usize,
                title.as_ptr(),
            );
        }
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
    let mut point = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
    }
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
    unsafe {
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(hmenu);
    }
    if runtime.destroyed.get() {
        return;
    }
    match command {
        ID_SHOW => post_request(
            hwnd,
            &runtime.requests,
            Request::Action(Action::Visible(!panel.preferences.visible)),
        ),
        ID_REFRESH_PICK => post_request(hwnd, &runtime.requests, Request::OpenForRefresh),
        ID_OVERVIEW => open_dashboard(runtime),
        ID_SETTINGS => post_request(hwnd, &runtime.requests, Request::OpenSettings),
        ID_ABOUT => show_message(
            hwnd,
            &localized(language, "关于 AgentMochi", "About AgentMochi"),
            &about_text_for(language),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        ),
        ID_AUTOSTART => handle_autostart(hwnd, &exe),
        ID_EXIT => {
            runtime.exit_code.set(0);
            request_destroy(runtime);
        }
        command
            if command >= ID_MODE_BASE
                && command
                    < ID_MODE_BASE + agentmochi_core::summary::SummaryMode::ALL.len() as u32 =>
        {
            let mode =
                agentmochi_core::summary::SummaryMode::ALL[(command - ID_MODE_BASE) as usize];
            post_request(hwnd, &runtime.requests, Request::Action(Action::Mode(mode)));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn mutex_name_is_session_local() {
        assert!(INSTANCE_MUTEX.starts_with(r"Local\"));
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
    fn tooltip_fits_and_is_truncated_with_null() {
        let mut tip = [1u16; 4];
        copy_wide_fixed(&mut tip, "abcdefgh");
        assert_eq!(tip, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        let mut full = [0u16; 128];
        copy_wide_fixed(&mut full, TOOLTIP);
        let units: Vec<u16> = full.iter().copied().take_while(|unit| *unit != 0).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), TOOLTIP);
    }

    #[test]
    fn fallback_tooltip_fits_and_differs_from_normal_tooltip() {
        assert_eq!(tooltip(false), TOOLTIP);
        assert_ne!(tooltip(true), TOOLTIP);
        assert!(tooltip(true).contains("任务栏摘要"));
        let mut full = [0u16; 128];
        copy_wide_fixed(&mut full, tooltip(true));
        let units: Vec<u16> = full.iter().copied().take_while(|unit| *unit != 0).collect();
        assert_eq!(
            String::from_utf16(&units).unwrap(),
            "AgentMochi（麻薯）· 任务栏摘要暂不可用"
        );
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
