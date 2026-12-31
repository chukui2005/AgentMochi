use super::*;

fn test_owner(style: u32) -> HWND {
    unsafe {
        let owner = CreateWindowExW(
            style,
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
        owner
    }
}

#[test]
#[ignore = "Drives a native dashboard with two offline accounts on an isolated desktop"]
fn desktop_dashboard_switching() {
    use agentmochi_ui::{Entry, Series};
    use windows_sys::Win32::UI::HiDpi::*;
    let data = || {
        let series = |key: &str, value: &str, unit: &str| Series {
            key: key.into(),
            label: key.into(),
            value: Some(value.into()),
            unit: unit.into(),
            ..Default::default()
        };
        Board {
            update_ready: false,
            entries: vec![
                Entry {
                    id: 1,
                    provider: "DeepSeek",
                    mark: "DS",
                    alias: "Balance".into(),
                    series: vec![series("Balance", "12.30", "CNY")],
                    ..Default::default()
                },
                Entry {
                    id: 2,
                    provider: "Codex",
                    mark: "CX",
                    alias: "Quota".into(),
                    series: vec![series("7 d", "54", "%"), series("Credits", "0", "")],
                    ..Default::default()
                },
            ],
        }
    };
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let owner = test_owner(0);
        for software in [false, true] {
            assert!(show(
                owner,
                Rc::new(RefCell::new(vec![])),
                Box::new(data),
                Some(2),
                false,
                false
            ));
            // Let the test decide exactly when refreshes reach the window.
            let (refresh, rx) = mpsc::channel();
            let (h, scale) = STATE.with_borrow_mut(|s| {
                let p = s.as_mut().unwrap();
                p.rx = rx;
                p.board = Some(data());
                if software {
                    p.fallback = Some(Box::default());
                }
                (p.hwnd, p.scale)
            });
            let frame = || {
                STATE.with_borrow(|s| {
                    let p = s.as_ref().unwrap();
                    assert_eq!(p.fallback.is_some(), software);
                    let px = match &p.fallback {
                        Some(ui) => ui.pixels.as_flattened(),
                        None => p.renderer.pixels.as_slice(),
                    };
                    // Selected tab underline, readings, active metric and trend
                    // title. Exclude the clock and hovered navigation controls.
                    let row = |y: f32| (y * scale) as usize * p.w as usize * 4;
                    let mut hash = crc32fast::Hasher::new();
                    hash.update(&px[row(95.)..row(99.)]);
                    hash.update(&px[row(140.)..row(264.)]);
                    for line in px[row(274.)..row(300.)].chunks_exact(p.w as usize * 4) {
                        hash.update(&line[..(320. * scale) as usize * 4]);
                    }
                    (hash.finalize(), px.as_ptr() as usize)
                })
            };
            let repaint = || {
                InvalidateRect(h, null_mut(), 0);
                UpdateWindow(h);
                frame()
            };
            let (quota, buf) = repaint();
            let switch = |x: f32, y: f32| {
                let pos = ((y * scale) as isize) << 16 | (x * scale) as isize;
                for msg in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                    SendMessageW(h, msg, 0, pos);
                }
                let (selected, addr) = frame();
                if !software {
                    // The previous implementation kept the old allocation alive
                    // for a second, asynchronous presentation over the new one.
                    assert_eq!(addr, buf, "native switch replaced the full-page buffer");
                }
                assert_eq!(repaint().0, selected, "second paint changed selection");
                selected
            };
            let credits = switch(375., 287.);
            refresh.send(data()).unwrap();
            SendMessageW(h, WM_TIMER, 1, 0);
            assert_eq!(repaint().0, credits, "initial load stole metric selection");
            let balance = switch(118., 74.);
            assert_ne!(quota, credits);
            assert_ne!(balance, credits);
            assert_ne!(balance, quota);
            for _ in 0..3 {
                assert_eq!(switch(316., 74.), quota);
                assert_eq!(switch(375., 287.), credits);
                assert_eq!(switch(375., 287.), quota);
                assert_eq!(switch(34., 74.), balance);
            }
            refresh.send(data()).unwrap();
            SendMessageW(h, WM_TIMER, 2, 0);
            assert_eq!(repaint().0, balance, "refresh stole account selection");
            SendMessageW(h, WM_TIMER, DROP_RENDER_CACHE, 0);
            assert_eq!(
                repaint().0,
                balance,
                "recreating the target changed the account"
            );
            assert_eq!(switch(406., 74.), quota);
            switch(224., 218.);
            SendMessageW(h, 0x02A3, 0, 0); // WM_MOUSELEAVE clears the row hover.
            assert_eq!(repaint().0, credits, "row and trend controls disagree");
            eprintln!("software={software}: 16 switches, refresh and repaint OK");

            // No more data arrives. The visible rate must still disappear at
            // the deadline, with no reload or pointer input.
            KillTimer(h, 1);
            KillTimer(h, 2);
            let now = agentmochi_ui::now();
            let mut temporary = data();
            let entry = &mut temporary.entries[1];
            entry.updated = Some(now);
            let q = &mut entry.series[0];
            q.key = "quota/weekly".into();
            q.reset = Some(now + 3600);
            q.points = vec![(now - 300, 56.), (now - 150, 55.), (now, 54.)];
            q.recent = vec![agentmochi_ui::RecentUsage {
                points_per_hour: "24".into(),
                valid_through: now + 1,
                exhaustion: None,
            }];
            STATE.with_borrow_mut(|s| {
                let popup = s.as_mut().unwrap();
                popup.board = Some(temporary);
                popup.view = Dashboard::new(Some(2), false);
            });
            let active = repaint().0;
            let next = || STATE.with_borrow(|s| s.as_ref().unwrap().view.next_reading_change());
            assert_eq!(next(), Some(now + 2));
            let start = std::time::Instant::now();
            let mut timer = MSG::default();
            while next().is_some() {
                assert!(
                    start.elapsed().as_secs() < 6,
                    "timed out waiting for cached reading expiry"
                );
                if PeekMessageW(&mut timer, h, WM_TIMER, WM_TIMER, PM_REMOVE) != 0 {
                    DispatchMessageW(&timer);
                    UpdateWindow(h);
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            assert_ne!(active, frame().0, "stale rate still painted");
            DestroyWindow(h);
        }
        DestroyWindow(owner);
    }
}

#[test]
#[ignore = "Opens and closes fifty native dashboards and a delayed loader"]
fn desktop_dashboard_privacy_cycles() {
    use std::time::{Duration, Instant};
    unsafe {
        let owner = test_owner(WS_EX_TOOLWINDOW);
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
        let owner = test_owner(WS_EX_TOOLWINDOW);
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
    eprintln!("high={high} transparent={transparent}");
    let data = || Board {
        update_ready: false,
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
        let owner = test_owner(0);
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
