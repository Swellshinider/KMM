use std::{
    ptr,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};

use tokio_util::sync::CancellationToken;

use crate::motion::Rect;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
    },
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_F9,
        },
        WindowsAndMessaging::{
            EnumChildWindows, EnumWindows, GA_ROOT, GetAncestor, GetClassNameW, GetClientRect,
            GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, IsChild, IsWindow,
            IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY, WindowFromPoint,
        },
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContentGeometry {
    pub pid: u32,
    pub root: usize,
    pub content: usize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Monitor containing the content area; any move or resolution change invalidates calibration.
    pub monitor: Rect,
}

fn class_name(hwnd: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: `name` is a writable buffer with the passed capacity.
    let length = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: the output pointer is valid; a stale HWND yields zero.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

struct Windows {
    pid: u32,
    handles: Vec<usize>,
}

unsafe extern "system" fn collect_roots(hwnd: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumWindows invokes this callback synchronously with our Windows pointer.
    let windows = unsafe { &mut *(data as *mut Windows) };
    // SAFETY: querying a window does not take ownership of its handle.
    if unsafe { IsWindowVisible(hwnd) } != 0
        && process_id(hwnd) == windows.pid
        && class_name(hwnd) == "Chrome_WidgetWin_1"
    {
        windows.handles.push(hwnd as usize);
    }
    1
}

unsafe extern "system" fn collect_content(hwnd: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumChildWindows invokes this callback synchronously with our Vec pointer.
    let handles = unsafe { &mut *(data as *mut Vec<usize>) };
    // shortcut: Chromium's internal child class can change, replace discovery when a supported browser removes it.
    if unsafe { IsWindowVisible(hwnd) } != 0 && class_name(hwnd) == "Chrome_RenderWidgetHostHWND" {
        handles.push(hwnd as usize);
    }
    1
}

impl ContentGeometry {
    /// Must run on the dedicated per-monitor-DPI-aware input thread.
    pub(crate) fn read(pid: u32, selected_root: usize) -> Result<Self, String> {
        if pid == 0 {
            return Err("Browser process ID is invalid".into());
        }
        let mut roots = Windows {
            pid,
            handles: Vec::new(),
        };
        // SAFETY: callbacks only collect borrowed handles and the data pointer lives through enumeration.
        unsafe {
            EnumWindows(Some(collect_roots), &mut roots as *mut Windows as LPARAM);
        }
        let [root] = roots.handles.as_slice() else {
            return Err(
                "Expected exactly one visible window in the dedicated browser process".into(),
            );
        };
        if *root != selected_root {
            return Err("Selected window is not the dedicated browser window".into());
        }
        // SAFETY: foreground query returns a borrowed handle.
        if unsafe { GetForegroundWindow() } as usize != *root {
            return Err("Dedicated browser window must be in the foreground".into());
        }
        let mut children = Vec::<usize>::new();
        // SAFETY: same synchronous callback lifetime as above.
        unsafe {
            EnumChildWindows(
                *root as HWND,
                Some(collect_content),
                &mut children as *mut Vec<usize> as LPARAM,
            );
        }
        let [content] = children.as_slice() else {
            return Err("Browser content window is missing or ambiguous".into());
        };
        let mut geometry = Self {
            pid,
            root: *root,
            content: *content,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            monitor: Rect::at_origin(0, 0),
        };
        geometry.refresh()?;
        geometry.check_bounds()?;
        Ok(geometry)
    }

    fn refresh(&mut self) -> Result<(), String> {
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: output structures are valid; stale handles are rejected by the APIs.
        if unsafe { GetClientRect(self.content as HWND, &mut rect) } == 0
            || unsafe { ClientToScreen(self.content as HWND, &mut origin) } == 0
        {
            return Err("Cannot read native browser content geometry".into());
        }
        self.x = origin.x;
        self.y = origin.y;
        self.width = rect.right - rect.left;
        self.height = rect.bottom - rect.top;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the monitor handle comes from the content window and `info` has its documented size.
        let monitor = unsafe { MonitorFromWindow(self.content as HWND, MONITOR_DEFAULTTONULL) };
        if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return Err("Cannot read the browser content monitor".into());
        }
        self.monitor = Rect {
            x: info.rcMonitor.left,
            y: info.rcMonitor.top,
            width: info.rcMonitor.right - info.rcMonitor.left,
            height: info.rcMonitor.bottom - info.rcMonitor.top,
        };
        Ok(())
    }

    fn check_bounds(&self) -> Result<(), String> {
        let monitor = self.monitor;
        if self.width <= 0
            || self.height <= 0
            || monitor.width <= 0
            || monitor.height <= 0
            || i64::from(self.x) < i64::from(monitor.x)
            || i64::from(self.y) < i64::from(monitor.y)
            || i64::from(self.x) + i64::from(self.width)
                > i64::from(monitor.x) + i64::from(monitor.width)
            || i64::from(self.y) + i64::from(self.height)
                > i64::from(monitor.y) + i64::from(monitor.height)
        {
            return Err("Browser content must lie wholly on one display".into());
        }
        Ok(())
    }

    pub(crate) fn validate_viewport(
        &self,
        width: f64,
        height: f64,
        dpr: f64,
    ) -> Result<(), String> {
        self.check_bounds()?;
        if !width.is_finite()
            || !height.is_finite()
            || !dpr.is_finite()
            || width <= 0.0
            || height <= 0.0
            || dpr <= 0.0
            || (width * dpr - f64::from(self.width)).abs() > 2.0
            || (height * dpr - f64::from(self.height)).abs() > 2.0
        {
            return Err("CSS viewport and native content geometry do not agree".into());
        }
        Ok(())
    }

    pub(crate) fn point(&self, x: f64, y: f64, dpr: f64) -> Result<(i32, i32), String> {
        self.check_bounds()?;
        let (dx, dy) = ((x * dpr).round(), (y * dpr).round());
        if !x.is_finite()
            || !y.is_finite()
            || !dpr.is_finite()
            || x < 0.0
            || y < 0.0
            || dpr <= 0.0
            || dx < 0.0
            || dy < 0.0
            || dx >= f64::from(self.width)
            || dy >= f64::from(self.height)
        {
            return Err("Target CSS point is outside browser content".into());
        }
        Ok((self.x + dx as i32, self.y + dy as i32))
    }

    pub(crate) fn verify(&self, point: Option<(i32, i32)>) -> Result<(), String> {
        let (root, content) = (self.root as HWND, self.content as HWND);
        // SAFETY: only read-only window queries; stale handles fail closed.
        if unsafe { IsWindow(root) } == 0
            || unsafe { IsWindow(content) } == 0
            || unsafe { IsWindowVisible(root) } == 0
            || unsafe { IsWindowVisible(content) } == 0
            || unsafe { GetForegroundWindow() } != root
            || process_id(root) != self.pid
            || unsafe { GetAncestor(content, GA_ROOT) } != root
            || class_name(content) != "Chrome_RenderWidgetHostHWND"
        {
            return Err("Browser window changed or lost focus".into());
        }
        let mut current = *self;
        current.refresh()?;
        current.check_bounds()?;
        if current != *self {
            return Err("Browser geometry changed during the action".into());
        }
        if let Some((x, y)) = point {
            if x < self.x
                || y < self.y
                || i64::from(x) >= i64::from(self.x) + i64::from(self.width)
                || i64::from(y) >= i64::from(self.y) + i64::from(self.height)
            {
                return Err("Native target point is outside browser content".into());
            }
            // SAFETY: WindowFromPoint and ancestry queries do not alter focus or input.
            let hit = unsafe { WindowFromPoint(POINT { x, y }) };
            if hit.is_null()
                || unsafe { GetAncestor(hit, GA_ROOT) } != root
                || (hit != content && unsafe { IsChild(content, hit) } == 0)
            {
                return Err("A native window obscures the target point".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn cursor_position() -> Result<(i32, i32), String> {
    let mut point = POINT::default();
    // SAFETY: output pointer is valid, coordinate interpretation belongs to the caller's DPI context.
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return Err("Cannot read native cursor position".into());
    }
    Ok((point.x, point.y))
}

pub(crate) struct HotkeyGuard {
    stop: CancellationToken,
    thread: Option<JoinHandle<()>>,
}

impl HotkeyGuard {
    pub(crate) fn start(shutdown: CancellationToken) -> Result<Self, String> {
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let (ready, response) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("kmm-stop-hotkey".into())
            .spawn(move || {
                const ID: i32 = 1;
                // SAFETY: no HWND registers the key to this thread; unregistration happens on the same thread.
                if unsafe {
                    RegisterHotKey(
                        ptr::null_mut(),
                        ID,
                        MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                        u32::from(VK_F9),
                    )
                } == 0
                {
                    let _ = ready.send(Err(format!(
                        "Cannot register Ctrl+Alt+F9 emergency stop: {}",
                        std::io::Error::last_os_error()
                    )));
                    return;
                }
                let _ = ready.send(Ok(()));
                while !stopped.is_cancelled() && !shutdown.is_cancelled() {
                    let mut message = MSG::default();
                    // SAFETY: only this thread's hotkey messages are removed into a valid MSG buffer.
                    while unsafe {
                        PeekMessageW(
                            &mut message,
                            ptr::null_mut(),
                            WM_HOTKEY,
                            WM_HOTKEY,
                            PM_REMOVE,
                        )
                    } != 0
                    {
                        if message.wParam == ID as usize {
                            shutdown.cancel();
                            eprintln!(
                                "Emergency stop: mouse input disabled; restart KMM to resume."
                            );
                        }
                    }
                    thread::sleep(Duration::from_millis(8));
                }
                // SAFETY: this thread owns the registration.
                unsafe {
                    UnregisterHotKey(ptr::null_mut(), ID);
                }
            })
            .map_err(|error| format!("Cannot start emergency stop: {error}"))?;
        match response.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                thread: Some(thread),
            }),
            result => {
                let _ = thread.join();
                Err(match result {
                    Ok(Err(error)) => error,
                    _ => "Emergency-stop thread failed during startup".into(),
                })
            }
        }
    }
}

impl Drop for HotkeyGuard {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
