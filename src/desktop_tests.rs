use super::*;

#[test]
fn hwnd_hex_round_trips_and_rejects_invalid_ids() {
    assert_eq!(format_hwnd(0x1a04f2), "1a04f2");
    assert_eq!(parse_hwnd("1a04f2").unwrap(), 0x1a04f2);
    assert_eq!(parse_hwnd("0x1A04F2").unwrap(), 0x1a04f2);
    assert_eq!(parse_hwnd("  0Xff ").unwrap(), 0xff);

    for bad in [
        "",
        "0",
        "0x0",
        "xyz",
        "-1",
        "1a04f2g",
        "0x1234567890abcdef0",
    ] {
        assert!(parse_hwnd(bad).is_err(), "{bad} should fail");
    }
}

#[test]
fn bounds_must_lie_wholly_inside_one_monitor_at_any_origin() {
    let valid = DesktopBounds {
        x: 10,
        y: 20,
        width: 100,
        height: 80,
    };
    let primary = Rect::at_origin(1920, 1080);
    assert!(within(valid, primary));
    for bounds in [
        DesktopBounds { x: -1, ..valid },
        DesktopBounds { y: -1, ..valid },
        DesktopBounds { x: 1900, ..valid },
        DesktopBounds { y: 1050, ..valid },
        DesktopBounds { width: 0, ..valid },
        DesktopBounds {
            x: i32::MAX,
            width: u32::MAX,
            ..valid
        },
    ] {
        assert!(!within(bounds, primary));
    }
    assert!(!within(valid, Rect::at_origin(0, 1080)));

    for monitor in [
        Rect {
            x: -2560,
            y: 0,
            width: 2560,
            height: 1440,
        },
        Rect {
            x: 1920,
            y: -200,
            width: 1280,
            height: 1024,
        },
        Rect {
            x: 0,
            y: -1080,
            width: 1920,
            height: 1080,
        },
    ] {
        let inside = DesktopBounds {
            x: monitor.x + 10,
            y: monitor.y + 10,
            width: 100,
            height: 80,
        };
        assert!(within(inside, monitor), "{monitor:?}");
        let spanning = DesktopBounds {
            x: monitor.x - 50,
            ..inside
        };
        assert!(!within(spanning, monitor), "{monitor:?}");
    }
}

#[test]
fn apps_filters_keep_every_match_in_order() {
    let windows = [
        (1, "Relatório de AÇÃO - Editor"),
        (2, "relatório de ação (2)"),
        (1, "Calculator"),
    ];
    let matches = |monitor: Option<u32>, find: Option<&str>| {
        windows
            .iter()
            .enumerate()
            .filter(|(_, (id, name))| listed(*id, name, monitor, find))
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    assert_eq!(matches(None, Some("Ação")), [0, 1]);
    assert_eq!(matches(Some(2), Some("ação")), [1]);
    assert_eq!(matches(Some(1), None), [0, 2]);
    assert_eq!(matches(None, None), [0, 1, 2]);
    assert!(matches(None, Some("missing")).is_empty());
    assert!(matches(Some(2), Some("calc")).is_empty());
}

#[test]
fn full_title_reaches_past_the_listed_name_limit() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};

    let expected = format!("{}unique ending", "x".repeat(400));
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (class, title) = (wide("STATIC"), wide(&expected));
    // SAFETY: both strings are NUL-terminated and outlive the call; the window is never shown.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    assert!(!hwnd.is_null());
    let read = full_title(hwnd);
    // SAFETY: the window was created above on this thread and is destroyed once.
    unsafe { DestroyWindow(hwnd) };
    assert_eq!(read, expected);
}

#[test]
fn a_window_is_gone_once_hidden_or_destroyed() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_HIDE, ShowWindow, WS_EX_NOACTIVATE, WS_POPUP, WS_VISIBLE,
    };

    let class = "STATIC\0".encode_utf16().collect::<Vec<u16>>();
    // SAFETY: the class name is NUL-terminated; the tiny window is off-screen and never activated.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            ptr::null(),
            WS_POPUP | WS_VISIBLE,
            -32000,
            -32000,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    assert!(!hwnd.is_null());
    // SAFETY: plain query of the calling thread.
    let (pid, thread) = (std::process::id(), unsafe { GetCurrentThreadId() });
    let shown = is_gone(hwnd, pid, thread);
    let reused = is_gone(hwnd, pid.wrapping_add(1), thread);
    // SAFETY: the window was created above on this thread.
    unsafe { ShowWindow(hwnd, SW_HIDE) };
    let hidden = is_gone(hwnd, pid, thread);
    // SAFETY: the window was created above on this thread and is destroyed once.
    unsafe { DestroyWindow(hwnd) };
    assert!(!shown);
    assert!(reused && hidden);
    assert!(is_gone(hwnd, pid, thread));
}

#[test]
fn denied_activation_times_out_and_cancellation_stops_polling() {
    let mut calls = 0;
    let result = wait_for_activation(
        Instant::now(),
        || false,
        || {
            calls += 1;
            Ok(None)
        },
    );
    assert_eq!(calls, 1);
    assert!(result.unwrap_err().contains("Windows denied focus"));
    let result = wait_for_activation(
        Instant::now() + ACTIVATION_TIMEOUT,
        || true,
        || panic!("Cancellation must stop foreground polling"),
    );
    assert_eq!(result.unwrap_err(), "Window focus cancelled");
}

#[test]
fn monitor_listing_matches_the_windows_virtual_screen() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    let (list, metrics) = std::thread::spawn(|| {
        crate::input::use_physical_pixels().unwrap();
        // SAFETY: plain metric queries.
        let metrics = unsafe {
            Rect {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        };
        (list_monitors().unwrap(), metrics)
    })
    .join()
    .unwrap();
    assert_eq!(list.virtual_desktop, metrics);
    assert_eq!(list.monitors.iter().filter(|m| m.primary).count(), 1);
    assert!(list.monitors[0].primary, "primary monitor is listed first");
    assert_eq!(list.monitors[0].id, 1);
    for (idx, monitor) in list.monitors.iter().enumerate() {
        assert_eq!(monitor.id, (idx + 1) as u32);
        assert!(monitor.dpi >= 96 && (monitor.scale - f64::from(monitor.dpi) / 96.0).abs() < 1e-9);
        assert!(monitor.bounds.width > 0 && monitor.work_area.width <= monitor.bounds.width);
        assert!(monitor.refresh_rate_hz > 0);
        assert!(
            list.virtual_desktop
                .contains((monitor.bounds.x, monitor.bounds.y))
        );
    }
}
