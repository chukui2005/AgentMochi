use super::*;

#[test]
#[ignore = "Opens and closes fifty native dashboards and a delayed loader"]
fn desktop_dashboard_privacy_cycles() {
    use std::time::{Duration, Instant};
    unsafe {
        let owner = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            windows_sys::core::w!("STATIC"),
            null_mut(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null_mut()),
            null_mut(),
        );
        assert!(!owner.is_null());
        let stress = std::env::var_os("MOCHI_DASHBOARD_STRESS").is_some();
        let cycles = if stress { 1000 } else { 50 };
        let hold = Duration::from_millis(if stress { 32 } else { 120 });
        // Dispatch queued activation and cleanup work even between popups,
        // as the real tray does. Leaving it queued distorts resource readings.
        let pump = |duration: Duration| {
            let start = Instant::now();
            let mut msg = MSG::default();
            while start.elapsed() < duration {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        for cycle in 0..=cycles {
            let (alive, released) = mpsc::channel::<()>();
            let (started, ready) = mpsc::channel();
            let (resume, gate) = mpsc::channel();
            let delayed = cycle == cycles;
            let load = Box::new(move || {
                let _keep_alive = &alive;
                started.send(()).unwrap();
                if delayed {
                    gate.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Board::default()
            });
            assert!(show(
                owner,
                Rc::new(RefCell::new(Vec::new())),
                load,
                None,
                false,
                true
            ));
            let hwnd = STATE.with(|s| s.borrow().as_ref().unwrap().hwnd);
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            if !delayed {
                let start = Instant::now();
                while STATE.with(|s| s.borrow().as_ref().unwrap().board.is_none()) {
                    assert!(start.elapsed() < Duration::from_secs(5));
                    SendMessageW(hwnd, WM_TIMER, 1, 0);
                    std::thread::yield_now();
                }
                UpdateWindow(hwnd);
                eprintln!("open {cycle}");
                pump(hold);
            }
            close_unprotected(null_mut());
            assert!(is_open(owner));
            if cycle % 2 == 1 {
                SendMessageW(hwnd, WM_CLOSE, 0, 0);
            } else {
                close_unprotected(owner);
            }
            assert_eq!(IsWindow(hwnd), 0);
            if delayed {
                resume.send(()).unwrap();
            }
            // The loader must exit promptly, even if its first result was late.
            assert_eq!(
                released.recv_timeout(Duration::from_secs(3)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            assert!(!is_open(owner));
            eprintln!("closed {cycle}");
            pump(hold);
        }
        if stress {
            eprintln!("settle");
            pump(Duration::from_secs(5));
        }
        DestroyWindow(owner);
    }
}

#[test]
#[ignore = "Switches activation between two temporary Windows popups"]
fn desktop_dashboard_reactivation() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, SetActiveWindow};
    unsafe {
        let owner = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            windows_sys::core::w!("STATIC"),
            null_mut(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null_mut()),
            null_mut(),
        );
        assert!(!owner.is_null());
        ShowWindow(owner, SW_SHOWNOACTIVATE);
        assert!(show(
            owner,
            Rc::new(RefCell::new(Vec::new())),
            Box::new(Board::default),
            None,
            false,
            true,
        ));
        let h = STATE.with(|s| s.borrow().as_ref().unwrap().hwnd);
        assert_ne!(IsWindowVisible(h), 0);
        let dispatch_pending = || {
            let mut msg = MSG::default();
            while IsWindow(h) != 0 && PeekMessageW(&mut msg, h, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        };
        SetActiveWindow(h);
        assert_eq!(GetActiveWindow(), h);
        // Both WM_ACTIVATE changes arrive synchronously, ahead of any posted
        // dismissal. An obsolete dismissal must not close the active popup.
        SetActiveWindow(owner);
        assert_eq!(GetActiveWindow(), owner);
        SetActiveWindow(h);
        assert_eq!(GetActiveWindow(), h);
        dispatch_pending();
        assert_ne!(IsWindowVisible(h), 0, "reactivated dashboard was closed");
        SetActiveWindow(owner);
        dispatch_pending();
        assert_eq!(IsWindow(h), 0, "real deactivation must dismiss");
        DestroyWindow(owner);
    }
}

#[test]
#[ignore = "Uses the current Windows theme and opens a temporary test dashboard"]
fn desktop_dashboard_accessibility() {
    use crate::glass;
    use agentmochi_ui::{Entry, Series};
    use windows_sys::Win32::UI::HiDpi::*;
    let high = glass::contrast();
    let transparent = crate::icon::preference("EnableTransparency");
    let motion = glass::animations_enabled();
    eprintln!("high={high} transparent={transparent} animation={motion}");
    let data = || Board {
        entries: vec![Entry {
            id: 1,
            provider: "Claude Code",
            mark: "CL",
            alias: "QA".into(),
            series: vec![Series {
                key: "five_hour".into(),
                label: "5 h".into(),
                unit: "%".into(),
                value: Some("42".into()),
                reset: Some(agentmochi_ui::now() + 3600),
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let owner = CreateWindowExW(
            0,
            windows_sys::core::w!("STATIC"),
            null_mut(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null_mut()),
            null_mut(),
        );
        assert!(!owner.is_null());
        let queue = Rc::new(RefCell::new(Vec::new()));
        assert!(show(
            owner,
            queue.clone(),
            Box::new(data),
            Some(1),
            false,
            false
        ));
        let h = STATE.with_borrow_mut(|s| {
            let p = s.as_mut().unwrap();
            p.board = Some(data());
            p.hwnd
        });
        let frame = || {
            STATE.with_borrow(|s| {
                let p = s.as_ref().unwrap();
                let pixels = &p.renderer.pixels;
                assert_eq!(pixels.len(), (p.w * p.h * 4) as usize);
                let bgra = pixels.as_chunks::<4>().0;
                if !p.glass {
                    assert!(bgra.iter().all(|v| v[3] == 255));
                }
                if high {
                    for color in [COLOR_WINDOW, COLOR_WINDOWTEXT] {
                        let [r, g, b, _] = GetSysColor(color).to_le_bytes();
                        assert!(bgra.contains(&[b, g, r, 255]));
                    }
                }
                if high || !motion {
                    assert!(p.transition.is_none());
                }
                (p.glass, crc32fast::hash(pixels))
            })
        };
        UpdateWindow(h);
        let (initial, overview) = frame();
        if high || !transparent {
            assert!(!initial);
        } else {
            glass::REJECT_BACKDROP.set(Some(0));
            SendMessageW(h, WM_DWMCOMPOSITIONCHANGED, 0, 0);
            UpdateWindow(h);
            let rejected = glass::REJECT_BACKDROP.take().unwrap();
            eprintln!("DWM rejection HRESULT={rejected:#x}");
            assert!(rejected < 0);
            assert!(!frame().0);
        }
        let plain = frame().1;
        SendMessageW(h, WM_KEYDOWN, 9, 0);
        assert_ne!(frame().1, plain, "keyboard focus must be visible");
        SendMessageW(h, WM_KEYDOWN, 13, 0);
        assert_ne!(frame().1, plain, "timeline must replace the overview");
        assert!(queue.borrow().is_empty());
        SendMessageW(h, WM_THEMECHANGED, 0, 0);
        UpdateWindow(h);
        let (restored, timeline) = frame();
        assert_eq!(restored, initial);
        assert_ne!(timeline, overview);
        eprintln!("glass={initial} focus, timeline, opacity, restore OK");
        glass::check_idle(h, "dashboard");
        SendMessageW(h, WM_KEYDOWN, 27, 0);
        assert_eq!(IsWindow(h), 0);
        DestroyWindow(owner);
    }
}
