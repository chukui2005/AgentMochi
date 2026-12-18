//! 原生 Win32 托盘宿主：隐藏顶层窗口、单实例互斥、图标、右键菜单与退出清理。
//!
//! 窗口过程只通过共享引用和 `Cell` 修改状态，不保留 `&mut`；
//! `DestroyWindow`、`TrackPopupMenuEx`、`MessageBoxW` 等可能重入的调用不会造成重叠借用。

use crate::{
    TrayBackground, TrayError,
    autostart::{self, AutostartError, AutostartState, HkcuRun},
    icon,
    lifecycle::{EnsureOutcome, TrayLifecycle},
    menu, wide,
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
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
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
            GetMessageW, GetWindowLongPtrW, HICON, HMENU, ICONINFO, KillTimer, MB_ICONINFORMATION,
            MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG,
            PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
            SetForegroundWindow, SetTimer, SetWindowLongPtrW, TPM_LEFTALIGN, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CLOSE,
            WM_DESTROY, WM_ENDSESSION, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER,
            WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
        },
    },
};

const CLASS_NAME: &str = "AgentMochiTrayWindow";
const WINDOW_TITLE: &str = "AgentMochi Tray";
/// `Local\` 命名空间按登录会话隔离。
const INSTANCE_MUTEX: &str = r"Local\AgentMochi.Tray";
const TRAY_ICON_ID: u32 = 1;
const CALLBACK_MESSAGE: u32 = WM_APP + 1;
const TIMER_ID: usize = 1;
const RETRY_INTERVAL_MS: u32 = 500;
const MAX_SHELL_ATTEMPTS: u32 = 20;
const TOOLTIP: &str = "AgentMochi（麻薯）";
const ID_ABOUT: u32 = 1;
const ID_AUTOSTART: u32 = 2;
const ID_EXIT: u32 = 3;

pub fn run(background: Option<Box<dyn TrayBackground>>) -> Result<(), TrayError> {
    let Some(_instance) = InstanceLock::acquire(INSTANCE_MUTEX)? else {
        // 重复启动不添加第二个入口，也不打扰已有实例。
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
    let runtime = Box::new(TrayRuntime {
        hwnd,
        icon: Cell::new(hicon),
        lifecycle: Cell::new(TrayLifecycle::new(MAX_SHELL_ATTEMPTS)),
        taskbar_created_msg,
        callback_msg: CALLBACK_MESSAGE,
        timer_armed: Cell::new(false),
        console_detached: Cell::new(false),
        exit_code: Cell::new(0),
        destroyed: Cell::new(false),
        released: Cell::new(false),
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
    lifecycle: Cell<TrayLifecycle>,
    taskbar_created_msg: u32,
    callback_msg: u32,
    timer_armed: Cell<bool>,
    console_detached: Cell<bool>,
    exit_code: Cell<i32>,
    destroyed: Cell<bool>,
    released: Cell<bool>,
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
    let size = icon::ICON_SIZE as i32;
    let pixels = icon::render_bgra();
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

unsafe fn notify_data(hwnd: HWND, hicon: HICON) -> NOTIFYICONDATAW {
    let mut sz_tip = [0u16; 128];
    copy_wide_fixed(&mut sz_tip, TOOLTIP);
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

unsafe fn shell_add(hwnd: HWND, hicon: HICON) -> bool {
    let data = unsafe { notify_data(hwnd, hicon) };
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 }
}

unsafe fn shell_modify(hwnd: HWND, hicon: HICON) -> bool {
    let data = unsafe { notify_data(hwnd, hicon) };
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
    let outcome = lifecycle.start(|| unsafe { shell_add(hwnd, hicon) });
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn retry_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    let hwnd = runtime.hwnd;
    let hicon = runtime.icon.get();
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.retry(|| unsafe { shell_add(hwnd, hicon) });
    runtime.lifecycle.set(lifecycle);
    outcome
}

fn taskbar_lifecycle(runtime: &TrayRuntime) -> EnsureOutcome {
    let hwnd = runtime.hwnd;
    let hicon = runtime.icon.get();
    let mut lifecycle = runtime.lifecycle.get();
    let outcome = lifecycle.on_taskbar_created(
        || unsafe { shell_modify(hwnd, hicon) },
        || unsafe { shell_add(hwnd, hicon) },
    );
    runtime.lifecycle.set(lifecycle);
    outcome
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
    let mut lifecycle = runtime.lifecycle.get();
    lifecycle.remove(|| unsafe { shell_delete(hwnd) });
    runtime.lifecycle.set(lifecycle);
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
        WM_TIMER => {
            handle_timer(runtime);
            0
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
                if (lparam as u32) & 0xFFFF == WM_RBUTTONUP {
                    show_menu(runtime);
                }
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

fn about_text() -> String {
    format!(
        "AgentMochi {}\n\nWindows 托盘入口。\n当前版本提供托盘图标、关于、登录时自动启动和退出；\n未授权账号不读取凭据、不联网；已授权账号在单实例托盘启动后按配置间隔后台采集。\n\n右键托盘图标可打开菜单。",
        env!("CARGO_PKG_VERSION")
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
    let model = menu::model(&view);
    let hmenu = unsafe { CreatePopupMenu() };
    if hmenu.is_null() {
        return;
    }
    unsafe {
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
        ID_ABOUT => show_message(
            hwnd,
            "关于 AgentMochi",
            &about_text(),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        ),
        ID_AUTOSTART => handle_autostart(hwnd, &exe),
        ID_EXIT => {
            runtime.exit_code.set(0);
            request_destroy(runtime);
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
    fn about_text_shows_current_version_and_scope_without_openspec_id() {
        let text = about_text();
        assert!(text.contains(concat!("AgentMochi ", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains("未授权账号不读取凭据、不联网"));
        assert!(text.contains("已授权账号"));
        assert!(text.contains("按配置间隔"));
        assert!(!text.contains("OpenSpec"));
    }
}
