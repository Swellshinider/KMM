use std::{
    ptr, thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ACCESS_DENIED, FILETIME, GetLastError, HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW,
            GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW,
            MonitorFromWindow,
        },
    },
    System::Threading::{
        AttachThreadInput, GetCurrentThreadId, GetProcessTimes, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{
            EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetForegroundWindow,
            GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
            IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, IsZoomed, MONITORINFOF_PRIMARY,
            PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindowAsync, WM_CLOSE,
            WS_EX_TOOLWINDOW,
        },
    },
};

use crate::{
    cancel::{CancelFlag, sleep_cancellable},
    input::use_physical_pixels,
    motion::Rect,
    output::name_contains,
    window_ops::{WindowState, classify},
};

const STALE: &str = "Window is closed or unavailable; run 'kmm apps' again";
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct DesktopBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub device: String,
    pub primary: bool,
    pub bounds: DesktopBounds,
    pub work_area: DesktopBounds,
    pub dpi: u32,
    pub scale: f64,
    pub refresh_rate_hz: u32,
    #[serde(skip)]
    pub hmonitor: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MonitorList {
    pub monitors: Vec<MonitorInfo>,
    pub virtual_desktop: Rect,
}

impl MonitorList {
    pub(crate) fn by_id(&self, id: u32) -> Result<&MonitorInfo, String> {
        self.monitors
            .iter()
            .find(|m| m.id == id)
            .ok_or_else(|| format!("Monitor {id} not found; run 'kmm monitors'"))
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WindowInfo {
    pub id: String,
    pub name: String,
    pub title: String,
    pub application: String,
    pub pid: u32,
    pub monitor_id: u32,
    pub monitor_device: String,
    pub bounds: DesktopBounds,
    pub rel_x: i32,
    pub rel_y: i32,
    pub dpi: u32,
    pub minimized: bool,
    pub state: WindowState,
    pub foreground: bool,
    pub single_monitor: bool,
    pub on_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    pid: u32,
    thread: u32,
    created: u64,
    class: String,
}

#[derive(Debug, Clone)]
pub(crate) struct WindowTarget {
    pub hwnd: usize,
    pub id: String,
    pub pid: u32,
    identity: Identity,
}

impl WindowTarget {
    /// Window class name, read when the window was resolved.
    pub(crate) fn class(&self) -> &str {
        &self.identity.class
    }
}

pub(crate) fn format_hwnd(hwnd: usize) -> String {
    format!("{hwnd:x}")
}

pub(crate) fn parse_hwnd(raw: &str) -> Result<usize, String> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.is_empty() || hex.len() > 16 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!(
            "Invalid app id '{raw}': expected hex handle (e.g. 1a04f2)"
        ));
    }
    let value = usize::from_str_radix(hex, 16)
        .map_err(|_| format!("Invalid app id '{raw}': expected hex handle (e.g. 1a04f2)"))?;
    if value == 0 {
        return Err("App id must be non-zero".into());
    }
    Ok(value)
}

impl WindowTarget {
    pub(crate) fn verify(&self) -> Result<(), String> {
        if !eligible(self.hwnd as HWND)
            || identity(self.hwnd as HWND).as_ref() != Some(&self.identity)
        {
            return Err(STALE.into());
        }
        Ok(())
    }

    pub(crate) fn snapshot(&self, monitors: &MonitorList) -> Result<WindowInfo, String> {
        self.verify()?;
        let hwnd = self.hwnd as HWND;
        let bounds = window_bounds(hwnd)?;
        let mut monitor = MONITORINFOEXW::default();
        monitor.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the monitor information buffer has the documented size and lifetime.
        if unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor as *mut MONITORINFOEXW as *mut MONITORINFO,
            )
        } == 0
        {
            return Err("Cannot read window monitor information".into());
        }
        let mut title_buf = [0u16; 301];
        // SAFETY: read-only queries on borrowed handles and a valid title buffer.
        let (length, minimized, maximized, foreground, dpi) = unsafe {
            (
                GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32),
                IsIconic(hwnd) != 0,
                IsZoomed(hwnd) != 0,
                GetForegroundWindow() == hwnd,
                GetDpiForWindow(hwnd),
            )
        };
        if dpi == 0 {
            return Err(STALE.into());
        }
        let device = wide_string(&monitor.szDevice);
        let mon_info = monitors.monitors.iter().find(|m| m.device == device);
        let (monitor_id, rel_x, rel_y) = match mon_info {
            Some(mon) => (mon.id, bounds.x - mon.bounds.x, bounds.y - mon.bounds.y),
            None => (0, bounds.x, bounds.y),
        };
        let title = String::from_utf16_lossy(&title_buf[..length.max(0) as usize]);
        let app = application(self.pid).unwrap_or_else(|_| "unknown".into());
        let name = if title.trim().is_empty() {
            app.clone()
        } else {
            title.clone()
        };
        let state = classify(
            Rect {
                x: bounds.x,
                y: bounds.y,
                width: bounds.width.try_into().unwrap_or(i32::MAX),
                height: bounds.height.try_into().unwrap_or(i32::MAX),
            },
            rect_of(&monitor.monitorInfo.rcWork),
            minimized,
            maximized,
        );
        let single_monitor = !minimized && within(bounds, rect_of(&monitor.monitorInfo.rcMonitor));
        let info = WindowInfo {
            id: self.id.clone(),
            name,
            title,
            application: app,
            pid: self.pid,
            monitor_id,
            monitor_device: device,
            bounds,
            rel_x,
            rel_y,
            dpi,
            minimized,
            state,
            foreground,
            single_monitor,
            on_primary: monitor.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        };
        self.verify()?;
        Ok(info)
    }
}

fn rect_of(rect: &RECT) -> Rect {
    Rect {
        x: rect.left,
        y: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

fn bounds_of(rect: &RECT) -> DesktopBounds {
    DesktopBounds {
        x: rect.left,
        y: rect.top,
        width: (rect.right - rect.left).max(0) as u32,
        height: (rect.bottom - rect.top).max(0) as u32,
    }
}

/// Whether `bounds` lies wholly inside `monitor`; the origin may be negative.
pub(crate) fn within(bounds: DesktopBounds, monitor: Rect) -> bool {
    let end = |origin: i32, size: i64| i64::from(origin) + size;
    monitor.width > 0
        && monitor.height > 0
        && bounds.width > 0
        && bounds.height > 0
        && bounds.x >= monitor.x
        && bounds.y >= monitor.y
        && end(bounds.x, bounds.width.into()) <= end(monitor.x, monitor.width.into())
        && end(bounds.y, bounds.height.into()) <= end(monitor.y, monitor.height.into())
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> i32 {
    // SAFETY: EnumDisplayMonitors invokes this synchronously with our Vec pointer.
    unsafe { &mut *(data as *mut Vec<HMONITOR>) }.push(monitor);
    1
}

fn refresh_rate_hz(device: &[u16]) -> u32 {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: `device` is NUL-terminated from MONITORINFOEXW::szDevice and `mode` has its exact size.
    if unsafe { EnumDisplaySettingsW(device.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0 {
        mode.dmDisplayFrequency
    } else {
        0
    }
}

pub(crate) fn list_monitors() -> Result<MonitorList, String> {
    use_physical_pixels()?;
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only appends to `handles`, which outlives this synchronous call.
    if unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            &mut handles as *mut Vec<HMONITOR> as LPARAM,
        )
    } == 0
    {
        return Err("Cannot enumerate monitors".into());
    }
    let mut monitors = Vec::with_capacity(handles.len());
    for handle in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        // SAFETY: valid handle from the enumeration and correctly sized output buffers.
        let known = unsafe {
            GetMonitorInfoW(handle, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) != 0
                && GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) >= 0
        };
        if !known || dpi_x == 0 {
            return Err("Monitor configuration changed during discovery; retry".into());
        }
        let hz = refresh_rate_hz(&info.szDevice);
        monitors.push(MonitorInfo {
            id: 0,
            name: String::new(),
            device: wide_string(&info.szDevice),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            bounds: bounds_of(&info.monitorInfo.rcMonitor),
            work_area: bounds_of(&info.monitorInfo.rcWork),
            dpi: dpi_x,
            scale: f64::from(dpi_x) / 96.0,
            refresh_rate_hz: hz,
            hmonitor: handle as usize,
        });
    }
    if monitors.is_empty() {
        return Err("No monitors found".into());
    }
    monitors.sort_by_key(|m| (!m.primary, m.bounds.x, m.bounds.y));
    for (idx, monitor) in monitors.iter_mut().enumerate() {
        let id = (idx + 1) as u32;
        monitor.id = id;
        monitor.name = format!("Monitor {id}");
    }
    let left = monitors.iter().map(|m| m.bounds.x).min().unwrap_or(0);
    let top = monitors.iter().map(|m| m.bounds.y).min().unwrap_or(0);
    let right = monitors
        .iter()
        .map(|m| i64::from(m.bounds.x) + i64::from(m.bounds.width))
        .max()
        .unwrap_or(0);
    let bottom = monitors
        .iter()
        .map(|m| i64::from(m.bounds.y) + i64::from(m.bounds.height))
        .max()
        .unwrap_or(0);
    Ok(MonitorList {
        virtual_desktop: Rect {
            x: left,
            y: top,
            width: (right - i64::from(left)) as i32,
            height: (bottom - i64::from(top)) as i32,
        },
        monitors,
    })
}

unsafe extern "system" fn collect_windows(hwnd: HWND, data: LPARAM) -> i32 {
    if eligible(hwnd) {
        // SAFETY: EnumWindows calls synchronously with the live Vec passed by list_apps.
        unsafe { &mut *(data as *mut Vec<usize>) }.push(hwnd as usize);
    }
    1
}

/// The whole window title; `WindowInfo` keeps only its first 300 UTF-16 units. The buffer is
/// fixed because `GetWindowTextLengthW` messages the window, which would block on a hung one.
fn full_title(hwnd: HWND) -> String {
    let mut title = vec![0u16; 32768];
    // SAFETY: the writable buffer has the declared capacity; the handle is only borrowed.
    let length = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    String::from_utf16_lossy(&title[..length.max(0) as usize])
}

/// Whether a window passes the `apps` monitor and `--find` filters.
fn listed(monitor_id: u32, name: &str, monitor_filter: Option<u32>, find: Option<&str>) -> bool {
    monitor_filter.is_none_or(|filter| filter == monitor_id)
        && find.is_none_or(|text| name_contains(name, text))
}

pub(crate) fn list_apps(
    monitor_filter: Option<u32>,
    find: Option<&str>,
) -> Result<Vec<WindowInfo>, String> {
    let monitors = list_monitors()?;
    if let Some(monitor_id) = monitor_filter {
        let _ = monitors.by_id(monitor_id)?;
    }
    let mut handles = Vec::<usize>::new();
    // SAFETY: the callback uses this vector synchronously and only collects borrowed handles.
    if unsafe {
        EnumWindows(
            Some(collect_windows),
            &mut handles as *mut Vec<usize> as LPARAM,
        )
    } == 0
    {
        return Err("Cannot enumerate desktop windows".into());
    }
    let mut windows = Vec::new();
    for hwnd in handles {
        let Some(ident) = identity(hwnd as HWND) else {
            continue;
        };
        let target = WindowTarget {
            hwnd,
            id: format_hwnd(hwnd),
            pid: ident.pid,
            identity: ident,
        };
        let Ok(info) = target.snapshot(&monitors) else {
            continue;
        };
        // An untitled window is searched by the name it is listed with (its application).
        let title = find
            .map(|_| full_title(hwnd as HWND))
            .filter(|title| !title.trim().is_empty());
        let name = title.as_deref().unwrap_or(&info.name);
        if listed(info.monitor_id, name, monitor_filter, find) {
            windows.push(info);
        }
    }
    Ok(windows)
}

pub(crate) fn resolve_window(app_id: &str) -> Result<WindowTarget, String> {
    use_physical_pixels()?;
    let hwnd = parse_hwnd(app_id)?;
    if !eligible(hwnd as HWND) {
        return Err(STALE.into());
    }
    let ident = identity(hwnd as HWND).ok_or(STALE)?;
    Ok(WindowTarget {
        hwnd,
        id: format_hwnd(hwnd),
        pid: ident.pid,
        identity: ident,
    })
}

pub(crate) fn focus_window(
    target: &WindowTarget,
    cancel: &CancelFlag,
) -> Result<WindowInfo, String> {
    let monitors = list_monitors()?;
    let deadline = Instant::now() + ACTIVATION_TIMEOUT;
    if cancel.is_cancelled() {
        return Err("Window focus cancelled".into());
    }
    target.verify()?;
    let hwnd = target.hwnd as HWND;
    // SAFETY: target identity was verified and both APIs request normal window-manager behavior.
    if unsafe { IsIconic(hwnd) } != 0 && unsafe { ShowWindowAsync(hwnd, SW_RESTORE) } == 0 {
        return Err("Cannot restore the selected window".into());
    }
    let mut requested = false;
    wait_for_activation(
        deadline,
        || cancel.is_cancelled(),
        || {
            target.verify()?;
            // SAFETY: read-only query of the still-validated native window.
            if unsafe { IsIconic(hwnd) } == 0 {
                if !requested {
                    request_foreground(hwnd);
                    requested = true;
                }
                // SAFETY: query returns the currently foreground borrowed HWND.
                if unsafe { GetForegroundWindow() } == hwnd {
                    let snapshot = target.snapshot(&monitors)?;
                    if snapshot.foreground && !snapshot.minimized {
                        return Ok(Some(snapshot));
                    }
                }
            }
            Ok(None)
        },
    )
}

const STATE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn window_state(target: &WindowTarget) -> Result<WindowState, String> {
    Ok(target.snapshot(&list_monitors()?)?.state)
}

/// Polls `check` until it yields a value; fails explicitly after 2s without retrying the request.
fn wait_for<T>(
    cancel: &CancelFlag,
    what: &str,
    mut check: impl FnMut() -> Result<Option<T>, String>,
) -> Result<T, String> {
    let deadline = Instant::now() + STATE_TIMEOUT;
    loop {
        if cancel.is_cancelled() {
            return Err("Window operation cancelled".into());
        }
        if let Some(value) = check()? {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(format!("{what} within 2s"));
        }
        sleep_cancellable(Duration::from_millis(15), cancel)?;
    }
}

/// Whether the window that `pid` and `thread` owned no longer exists or is invisible. A hung
/// window does not count as hidden, since Windows may swap it for a ghost. `eligible` is not
/// used: it also rejects cloaked or restyled windows that are still open.
fn is_gone(hwnd: HWND, pid: u32, thread: u32) -> bool {
    let mut owner = 0;
    // SAFETY: read-only queries that accept stale handles; the output pointer is valid.
    unsafe {
        IsWindow(hwnd) == 0
            || GetWindowThreadProcessId(hwnd, &mut owner) != thread
            || owner != pid
            || (IsWindowVisible(hwnd) == 0 && IsHungAppWindow(hwnd) == 0)
    }
}

/// Posts one `WM_CLOSE`, like clicking the X, and confirms the window is gone. The request is
/// never repeated or forced, and any dialog it raises is left for the user to answer.
fn close_window(target: &WindowTarget, cancel: &CancelFlag) -> Result<WindowState, String> {
    if cancel.is_cancelled() {
        return Err("Window operation cancelled".into());
    }
    target.verify()?;
    let hwnd = target.hwnd as HWND;
    // SAFETY: read-only query of the just-verified window.
    if unsafe { IsWindowEnabled(hwnd) } == 0 {
        return Err("Window is blocked by an open dialog; answer it first".into());
    }
    // SAFETY: WM_CLOSE carries no pointers; posting does not block on the target.
    if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
        // SAFETY: reads this thread's error code, set by the failed call above.
        if unsafe { GetLastError() } != ERROR_ACCESS_DENIED {
            return Err("Cannot ask the selected window to close".into());
        }
        let hint = if crate::session::is_elevated() {
            ""
        } else {
            "; for an administrator window, use 'kmm session start'"
        };
        return Err(format!("Windows denied the close request{hint}"));
    }
    let Identity { pid, thread, .. } = target.identity;
    wait_for(
        cancel,
        "Window stayed open (it may be asking to save changes; check it before trying again): \
         it did not close",
        || Ok(is_gone(hwnd, pid, thread).then_some(WindowState::Closed)),
    )
}

/// Minimize, maximize, restore, resize (visible frame, physical pixels), or close through the
/// window API.
pub(crate) fn apply_window_op(
    target: &WindowTarget,
    op: crate::window_ops::WindowOp,
    size: Option<[u32; 2]>,
    cancel: &CancelFlag,
) -> Result<WindowState, String> {
    use crate::window_ops::WindowOp;
    // Closing needs no geometry, and a closed window can no longer report a state.
    if op == WindowOp::Close {
        return close_window(target, cancel);
    }
    let before = window_state(target)?;
    if cancel.is_cancelled() {
        return Err("Window operation cancelled".into());
    }
    let hwnd = target.hwnd as HWND;
    let show = |command| {
        // SAFETY: target identity was just verified; the request is asynchronous and may be refused.
        if unsafe { ShowWindowAsync(hwnd, command) } == 0 {
            return Err("Cannot change the selected window state".to_string());
        }
        Ok(())
    };
    let settled = |want: &str, accept: &dyn Fn(WindowState) -> bool| {
        wait_for(cancel, &format!("Window did not become {want}"), || {
            let state = window_state(target)?;
            Ok(accept(state).then_some(state))
        })
    };
    match op {
        WindowOp::Minimize => {
            show(SW_MINIMIZE)?;
            settled("minimized", &|s| s == WindowState::Minimized)
        }
        WindowOp::Maximize => {
            show(SW_MAXIMIZE)?;
            settled("maximized", &|s| s == WindowState::Maximized)
        }
        WindowOp::Restore => match before {
            WindowState::Minimized | WindowState::Maximized => {
                show(SW_RESTORE)?;
                settled("restored", &|s| s != before)
            }
            other => Ok(other),
        },
        WindowOp::Resize => {
            let [width, height] = size.ok_or("resize requires a size")?;
            if matches!(before, WindowState::Minimized | WindowState::Maximized) {
                return Err(format!("Window is {before}; restore it before resizing"));
            }
            resize_visible(hwnd, width, height)?;
            wait_for(
                cancel,
                &format!(
                    "Window did not reach {width}x{height} (the app may enforce a size limit)"
                ),
                || {
                    let b = window_bounds(hwnd)?;
                    Ok(((b.width as i64 - i64::from(width)).abs() <= 1
                        && (b.height as i64 - i64::from(height)).abs() <= 1)
                        .then_some(()))
                },
            )?;
            window_state(target)
        }
        WindowOp::Snap | WindowOp::Unsnap => Err("snap and unsnap are driven by the runner".into()),
        WindowOp::Close => Err("close returns before the window state is read".into()),
    }
}

/// Sets the visible-frame size by compensating the invisible resize borders DWM excludes.
fn resize_visible(hwnd: HWND, width: u32, height: u32) -> Result<(), String> {
    let mut outer = RECT::default();
    // SAFETY: valid RECT out-parameter; the handle is only borrowed.
    if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
        return Err("Cannot read window bounds".into());
    }
    let visible = window_bounds(hwnd)?;
    let grow = |outer: i32, visible: u32, wanted: u32| {
        i32::try_from(wanted)
            .ok()
            .and_then(|w| w.checked_add(outer - i32::try_from(visible).ok()?))
            .filter(|v| *v > 0)
            .ok_or("Requested size is out of range")
    };
    let w = grow(outer.right - outer.left, visible.width, width)?;
    let h = grow(outer.bottom - outer.top, visible.height, height)?;
    // SAFETY: keeps position, z-order and activation; only the size changes.
    if unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            0,
            0,
            w,
            h,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    } == 0
    {
        return Err("Cannot resize the selected window".into());
    }
    Ok(())
}

/// Asks for foreground activation. While another process (for example the Snap Assist
/// flyout) owns the foreground, Windows denies a plain request, so input is briefly shared
/// with that thread first; no input is sent. Windows may still deny it.
fn request_foreground(hwnd: HWND) {
    // SAFETY: only borrowed handles are queried; the thread attachment is always undone and
    // the foreground request is a supported API that Windows may refuse.
    unsafe {
        let foreground = GetForegroundWindow();
        let their = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, ptr::null_mut())
        };
        let ours = GetCurrentThreadId();
        let attached = their != 0 && their != ours && AttachThreadInput(ours, their, 1) != 0;
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(ours, their, 0);
        }
    }
}

fn wide_string(value: &[u16]) -> String {
    String::from_utf16_lossy(
        &value[..value
            .iter()
            .position(|value| *value == 0)
            .unwrap_or(value.len())],
    )
}

fn class_name(hwnd: HWND) -> String {
    let mut class = [0u16; 256];
    // SAFETY: the writable buffer has the declared capacity.
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16_lossy(&class[..length.max(0) as usize])
}

fn identity(hwnd: HWND) -> Option<Identity> {
    let mut pid = 0;
    // SAFETY: query only; the output pointer is valid.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 || thread == 0 {
        return None;
    }
    // SAFETY: requests read-only process information without inheriting the handle.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all output buffers are valid and process is owned until CloseHandle.
    let success = unsafe {
        let result = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(process);
        result != 0 && exited.dwLowDateTime == 0 && exited.dwHighDateTime == 0
    };
    success.then(|| Identity {
        pid,
        thread,
        created: u64::from(created.dwLowDateTime) | (u64::from(created.dwHighDateTime) << 32),
        class: class_name(hwnd),
    })
}

fn application(pid: u32) -> Result<String, String> {
    // SAFETY: requests only process query access; failure is reported without a path.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err("Cannot read window process information".into());
    }
    let mut path = [0u16; 32768];
    let mut length = path.len() as u32;
    // SAFETY: buffer length is supplied to the API and the owned handle is closed exactly once.
    let success = unsafe {
        let result = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length);
        CloseHandle(process);
        result != 0
    };
    if !success {
        return Err("Cannot read window application name".into());
    }
    let name = &path[..length as usize];
    let start = name
        .iter()
        .rposition(|value| *value == u16::from(b'\\'))
        .map_or(0, |index| index + 1);
    Ok(String::from_utf16_lossy(&name[start..]))
}

fn eligible(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: all queries borrow the handle and use correctly sized output storage.
    unsafe {
        IsWindow(hwnd) != 0
            && IsWindowVisible(hwnd) != 0
            && GetAncestor(hwnd, GA_ROOT) == hwnd
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW as isize == 0
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                &mut cloaked as *mut u32 as _,
                size_of::<u32>() as u32,
            ) >= 0
            && cloaked == 0
    }
}

fn window_bounds(hwnd: HWND) -> Result<DesktopBounds, String> {
    let mut rect = RECT::default();
    // SAFETY: RECT has the expected size; queries do not take ownership of hwnd.
    let success = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rect as *mut RECT as _,
            size_of::<RECT>() as u32,
        ) >= 0
            || GetWindowRect(hwnd, &mut rect) != 0
    };
    if !success {
        return Err("Cannot read window bounds".into());
    }
    let width = i64::from(rect.right) - i64::from(rect.left);
    let height = i64::from(rect.bottom) - i64::from(rect.top);
    if width <= 0 || height <= 0 || width > u32::MAX as i64 || height > u32::MAX as i64 {
        return Err("Window bounds are invalid".into());
    }
    Ok(DesktopBounds {
        x: rect.left,
        y: rect.top,
        width: width as u32,
        height: height as u32,
    })
}

fn wait_for_activation(
    deadline: Instant,
    cancelled: impl Fn() -> bool,
    mut poll: impl FnMut() -> Result<Option<WindowInfo>, String>,
) -> Result<WindowInfo, String> {
    loop {
        if cancelled() {
            return Err("Window focus cancelled".into());
        }
        if let Some(snapshot) = poll()? {
            if cancelled() {
                return Err("Window focus cancelled".into());
            }
            return Ok(snapshot);
        }
        if Instant::now() >= deadline {
            return Err(crate::window_ops::FOCUS_DENIED.into());
        }
        thread::sleep(Duration::from_millis(8));
    }
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;
