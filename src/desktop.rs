use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ptr,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use schemars::JsonSchema;
use serde::Serialize;
use tokio::sync::oneshot;
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
        },
    },
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{
            DispatchMessageW, EVENT_OBJECT_DESTROY, EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor,
            GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
            GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
            IsZoomed, MONITORINFOF_PRIMARY, MSG, OBJID_WINDOW, PM_REMOVE, PeekMessageW,
            SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
            SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindowAsync, TranslateMessage,
            WINEVENT_OUTOFCONTEXT, WS_EX_TOOLWINDOW,
        },
    },
};

use crate::motion::Rect;

const STALE: &str = "Window reference is stale or unavailable; list windows again";
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(2);
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

thread_local! {
    // Out-of-context hooks execute on their registering message-loop thread.
    static WATCHED: RefCell<HashMap<usize, Weak<AtomicBool>>> = RefCell::new(HashMap::new());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct DesktopBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct WindowInfo {
    pub window_id: String,
    pub title: String,
    pub application: String,
    pub pid: u32,
    pub bounds: DesktopBounds,
    pub monitor: String,
    pub dpi: u32,
    pub minimized: bool,
    pub foreground: bool,
    /// Not minimized and wholly inside the one monitor named by `monitor`; required for capture and input.
    pub single_monitor: bool,
    /// Whether `monitor` is the primary display.
    pub on_primary: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct MonitorInfo {
    /// Device name, identical to `monitor` in window listings.
    pub monitor: String,
    pub primary: bool,
    pub bounds: DesktopBounds,
    pub work_area: DesktopBounds,
    pub dpi: u32,
    /// `dpi / 96`, the Windows display scale.
    pub scale: f64,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct MonitorList {
    pub monitors: Vec<MonitorInfo>,
    /// Bounding rectangle of all monitors; mouse coordinates may be negative inside it.
    pub virtual_desktop: Rect,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct WindowList {
    pub windows: Vec<WindowInfo>,
}

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    pid: u32,
    thread: u32,
    created: u64,
    class: String,
}

#[derive(Clone)]
pub(crate) struct WindowTarget {
    pub hwnd: usize,
    pub pid: u32,
    pub window_id: String,
    identity: Identity,
    alive: Arc<AtomicBool>,
}

impl WindowTarget {
    pub(crate) fn verify(&self) -> Result<(), String> {
        if !self.alive.load(Ordering::Acquire)
            || !eligible(self.hwnd as HWND)
            || identity(self.hwnd as HWND).as_ref() != Some(&self.identity)
        {
            self.alive.store(false, Ordering::Release);
            return Err(STALE.into());
        }
        Ok(())
    }

    /// The caller must use a per-monitor-DPI-aware thread.
    pub(crate) fn snapshot(&self) -> Result<WindowInfo, String> {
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
        let mut title = [0u16; 301];
        // SAFETY: these are read-only queries on borrowed handles and a valid title buffer.
        let (length, minimized, foreground, dpi) = unsafe {
            (
                GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32),
                IsIconic(hwnd) != 0,
                GetForegroundWindow() == hwnd,
                GetDpiForWindow(hwnd),
            )
        };
        if dpi == 0 {
            return Err(STALE.into());
        }
        let single_monitor = !minimized && within(bounds, rect_of(&monitor.monitorInfo.rcMonitor));
        let result = WindowInfo {
            window_id: self.window_id.clone(),
            title: String::from_utf16_lossy(&title[..length.max(0) as usize]),
            application: application(self.pid)?,
            pid: self.pid,
            bounds,
            monitor: wide_string(&monitor.szDevice),
            dpi,
            minimized,
            foreground,
            single_monitor,
            on_primary: monitor.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        };
        self.verify()?;
        Ok(result)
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
fn within(bounds: DesktopBounds, monitor: Rect) -> bool {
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

/// The caller must use a per-monitor-DPI-aware thread.
fn monitors() -> Result<MonitorList, String> {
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
            return Err("Monitor configuration changed during discovery; list again".into());
        }
        monitors.push(MonitorInfo {
            monitor: wide_string(&info.szDevice),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            bounds: bounds_of(&info.monitorInfo.rcMonitor),
            work_area: bounds_of(&info.monitorInfo.rcWork),
            dpi: dpi_x,
            scale: f64::from(dpi_x) / 96.0,
        });
    }
    if monitors.is_empty() {
        return Err("No monitors found".into());
    }
    monitors.sort_by_key(|m| (!m.primary, m.bounds.x, m.bounds.y));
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

unsafe extern "system" fn destroyed(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if object == OBJID_WINDOW && child == 0 {
        WATCHED.with(|watched| {
            if let Some(alive) = watched
                .borrow()
                .get(&(hwnd as usize))
                .and_then(Weak::upgrade)
            {
                alive.store(false, Ordering::Release);
            }
        });
    }
}

struct Registry {
    prefix: String,
    next_id: u64,
    targets: HashMap<usize, WindowTarget>,
}

impl Registry {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            prefix: format!(
                "w{time:x}-{:x}",
                NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed)
            ),
            next_id: 0,
            targets: HashMap::new(),
        }
    }

    fn register(&mut self, hwnd: usize, current: Identity) -> WindowTarget {
        if let Some(target) = self.targets.get(&hwnd) {
            if target.alive.load(Ordering::Acquire) && target.identity == current {
                return target.clone();
            }
            target.alive.store(false, Ordering::Release);
        }
        self.next_id += 1;
        let target = WindowTarget {
            hwnd,
            pid: current.pid,
            window_id: format!("{}-{}", self.prefix, self.next_id),
            identity: current,
            alive: Arc::new(AtomicBool::new(true)),
        };
        WATCHED.with(|watched| {
            watched
                .borrow_mut()
                .insert(hwnd, Arc::downgrade(&target.alive));
        });
        self.targets.insert(hwnd, target.clone());
        target
    }

    fn refresh(&mut self) -> Result<Vec<WindowTarget>, String> {
        let mut handles = Vec::<usize>::new();
        // SAFETY: the callback uses this vector synchronously and only collects borrowed handles.
        if unsafe { EnumWindows(Some(collect), &mut handles as *mut Vec<usize> as LPARAM) } == 0 {
            return Err("Cannot enumerate desktop windows".into());
        }
        let live: HashSet<_> = handles.iter().copied().collect();
        self.targets.retain(|hwnd, target| {
            let keep = live.contains(hwnd) && target.verify().is_ok();
            if !keep {
                target.alive.store(false, Ordering::Release);
            }
            keep
        });
        WATCHED.with(|watched| {
            watched
                .borrow_mut()
                .retain(|hwnd, _| self.targets.contains_key(hwnd))
        });
        Ok(handles
            .into_iter()
            .filter_map(|hwnd| identity(hwnd as HWND).map(|identity| self.register(hwnd, identity)))
            .collect())
    }

    fn resolve(&self, id: &str) -> Result<WindowTarget, String> {
        let target = self
            .targets
            .values()
            .find(|target| target.window_id == id)
            .ok_or(STALE)?;
        target.verify()?;
        Ok(target.clone())
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        for target in self.targets.values() {
            target.alive.store(false, Ordering::Release);
        }
        WATCHED.with(|watched| watched.borrow_mut().clear());
    }
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
    if eligible(hwnd) {
        // SAFETY: EnumWindows calls synchronously with the live Vec passed by refresh.
        unsafe { &mut *(data as *mut Vec<usize>) }.push(hwnd as usize);
    }
    1
}

enum Command {
    List(oneshot::Sender<Result<WindowList, String>>),
    Monitors(oneshot::Sender<Result<MonitorList, String>>),
    Resolve(String, oneshot::Sender<Result<WindowTarget, String>>),
    Browser(u32, oneshot::Sender<Result<WindowTarget, String>>),
}

struct Worker {
    sender: SyncSender<Command>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone)]
pub(crate) struct DesktopService(Arc<Worker>);

impl DesktopService {
    #[cfg(test)]
    pub(crate) fn fake() -> Self {
        let (sender, commands) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                match commands.recv_timeout(Duration::from_millis(8)) {
                    Ok(Command::List(reply)) => {
                        let _ = reply.send(Ok(WindowList {
                            windows: Vec::new(),
                        }));
                    }
                    Ok(Command::Monitors(reply)) => {
                        let _ = reply.send(Err("Monitor discovery is unavailable".into()));
                    }
                    Ok(Command::Resolve(_, reply) | Command::Browser(_, reply)) => {
                        let _ = reply.send(Err(STALE.into()));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self(Arc::new(Worker {
            sender,
            stop,
            thread: Some(thread),
        }))
    }

    pub(crate) fn new() -> Result<Self, String> {
        let (sender, commands) = mpsc::sync_channel(1);
        let (ready, response) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::Builder::new()
            .name("kmm-windows".into())
            .spawn(move || {
                if let Err(error) = crate::input::use_physical_pixels() {
                    let _ = ready.send(Err(error));
                    return;
                }
                // SAFETY: the hook callback and message loop remain alive on this thread until unhooked.
                let hook = unsafe {
                    SetWinEventHook(
                        EVENT_OBJECT_DESTROY,
                        EVENT_OBJECT_DESTROY,
                        ptr::null_mut(),
                        Some(destroyed),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    )
                };
                if hook.is_null() {
                    let _ = ready.send(Err("Cannot track window lifetime events".into()));
                    return;
                }
                let mut registry = Registry::new();
                if ready.send(Ok(())).is_err() {
                    // SAFETY: this thread owns the registered hook.
                    unsafe {
                        UnhookWinEvent(hook);
                    }
                    return;
                }
                while !stopped.load(Ordering::Acquire) {
                    let mut message = MSG::default();
                    // SAFETY: this thread owns its message queue and message storage is valid.
                    while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) }
                        != 0
                    {
                        unsafe {
                            TranslateMessage(&message);
                            DispatchMessageW(&message);
                        }
                    }
                    match commands.try_recv() {
                        Ok(Command::List(reply)) => {
                            if reply.is_closed() {
                                continue;
                            }
                            let result = registry.refresh().map(|targets| WindowList {
                                windows: targets
                                    .into_iter()
                                    .filter_map(|target| target.snapshot().ok())
                                    .collect(),
                            });
                            let _ = reply.send(result);
                        }
                        Ok(Command::Monitors(reply)) => {
                            if !reply.is_closed() {
                                let _ = reply.send(monitors());
                            }
                        }
                        Ok(Command::Resolve(id, reply)) => {
                            if !reply.is_closed() {
                                let _ = reply.send(registry.resolve(&id));
                            }
                        }
                        Ok(Command::Browser(pid, reply)) => {
                            if reply.is_closed() {
                                continue;
                            }
                            let result = registry.refresh().and_then(|targets| {
                                let mut matches = targets.into_iter().filter(|target| {
                                    target.pid == pid
                                        && target.identity.class == "Chrome_WidgetWin_1"
                                });
                                let target = matches
                                    .next()
                                    .ok_or("Dedicated browser window is unavailable")?;
                                if matches.next().is_some() {
                                    return Err(
                                        "Use exactly one window in the dedicated browser profile"
                                            .into(),
                                    );
                                }
                                target.verify()?;
                                Ok(target)
                            });
                            let _ = reply.send(result);
                        }
                        Err(mpsc::TryRecvError::Empty) => thread::sleep(Duration::from_millis(8)),
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                }
                // SAFETY: this thread owns the hook; dropping registry invalidates outstanding targets.
                unsafe {
                    UnhookWinEvent(hook);
                }
            })
            .map_err(|error| format!("Cannot start desktop discovery: {error}"))?;
        match response.recv() {
            Ok(Ok(())) => Ok(Self(Arc::new(Worker {
                sender,
                stop,
                thread: Some(thread),
            }))),
            result => {
                let _ = thread.join();
                Err(match result {
                    Ok(Err(error)) => error,
                    _ => "Desktop discovery stopped during startup".into(),
                })
            }
        }
    }

    fn send(&self, command: Command) -> Result<(), String> {
        self.0
            .sender
            .try_send(command)
            .map_err(|error| match error {
                TrySendError::Full(_) => {
                    "Desktop discovery is busy; retry after the current request".into()
                }
                TrySendError::Disconnected(_) => "Desktop discovery is unavailable".into(),
            })
    }

    pub(crate) async fn list(&self) -> Result<WindowList, String> {
        let (reply, response) = oneshot::channel();
        self.send(Command::List(reply))?;
        response
            .await
            .map_err(|_| "Desktop discovery stopped".to_string())?
    }

    pub(crate) async fn monitors(&self) -> Result<MonitorList, String> {
        let (reply, response) = oneshot::channel();
        self.send(Command::Monitors(reply))?;
        response
            .await
            .map_err(|_| "Desktop discovery stopped".to_string())?
    }

    pub(crate) async fn resolve(&self, id: &str) -> Result<WindowTarget, String> {
        let (reply, response) = oneshot::channel();
        self.send(Command::Resolve(id.to_owned(), reply))?;
        response
            .await
            .map_err(|_| "Desktop discovery stopped".to_string())?
    }

    pub(crate) async fn browser_window(&self, pid: u32) -> Result<WindowTarget, String> {
        let (reply, response) = oneshot::channel();
        self.send(Command::Browser(pid, reply))?;
        response
            .await
            .map_err(|_| "Desktop discovery stopped".to_string())?
    }
}

/// Called on the serialized input thread; changing focus never dispatches a click.
pub(crate) fn activate(
    target: &WindowTarget,
    cancelled: impl Fn() -> bool,
) -> Result<WindowInfo, String> {
    let deadline = Instant::now() + ACTIVATION_TIMEOUT;
    if cancelled() {
        return Err("Window activation cancelled".into());
    }
    target.verify()?;
    let hwnd = target.hwnd as HWND;
    // SAFETY: target identity was verified and both APIs only request normal window-manager behavior.
    if unsafe { IsIconic(hwnd) } != 0 && unsafe { ShowWindowAsync(hwnd, SW_RESTORE) } == 0 {
        return Err("Cannot restore the selected window".into());
    }
    let mut requested = false;
    wait_for_activation(deadline, cancelled, || {
        target.verify()?;
        // SAFETY: read-only query of the still-validated native window.
        if unsafe { IsIconic(hwnd) } == 0 {
            if !requested {
                // SAFETY: supported foreground request; Windows may deny it.
                unsafe {
                    SetForegroundWindow(hwnd);
                }
                requested = true;
            }
            // SAFETY: query returns the currently foreground borrowed HWND.
            if unsafe { GetForegroundWindow() } == hwnd {
                let snapshot = target.snapshot()?;
                if snapshot.foreground && !snapshot.minimized {
                    return Ok(Some(snapshot));
                }
            }
        }
        Ok(None)
    })
}

pub(crate) fn move_to_primary(
    target: &WindowTarget,
    cancelled: impl Fn() -> bool,
) -> Result<WindowInfo, String> {
    let deadline = Instant::now() + ACTIVATION_TIMEOUT;
    let check = || {
        if cancelled() {
            return Err("Window movement cancelled".to_string());
        }
        if Instant::now() >= deadline {
            return Err("Window movement timed out; inspect its current bounds".into());
        }
        target.verify()
    };
    check()?;
    let hwnd = target.hwnd as HWND;
    // SAFETY: normal window-manager restore; no input or privilege bypass.
    if unsafe { IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 } {
        if unsafe { ShowWindowAsync(hwnd, SW_RESTORE) } == 0 {
            return Err("Cannot restore the selected window for movement".into());
        }
        while unsafe { IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 } {
            check()?;
            thread::sleep(Duration::from_millis(8));
        }
    }
    let before = target.snapshot()?;
    if before.single_monitor && before.on_primary {
        return Ok(before);
    }
    let mut outer = RECT::default();
    // SAFETY: physical coordinates on the dedicated PMv2 input thread; output is valid.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
        return Err("Cannot read window position".into());
    }
    let (x, y) = primary_origin(before.bounds, outer.left, outer.top, width, height)?;
    check()?;
    // SAFETY: identity is current; an asynchronous request avoids blocking on a hung app.
    if unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        )
    } == 0
    {
        return Err("Windows refused to move the selected window".into());
    }
    loop {
        check()?;
        let current = target.snapshot()?;
        if current.single_monitor && current.on_primary {
            return Ok(current);
        }
        thread::sleep(Duration::from_millis(8));
    }
}

fn primary_origin(
    bounds: DesktopBounds,
    outer_x: i32,
    outer_y: i32,
    width: i32,
    height: i32,
) -> Result<(i32, i32), String> {
    if !within(
        DesktopBounds {
            x: 0,
            y: 0,
            ..bounds
        },
        Rect::at_origin(width, height),
    ) {
        return Err("Window is too large for the primary display; resize it first".into());
    }
    let x = i32::try_from(i64::from(outer_x) - i64::from(bounds.x))
        .map_err(|_| "Window position overflow")?;
    let y = i32::try_from(i64::from(outer_y) - i64::from(bounds.y))
        .map_err(|_| "Window position overflow")?;
    Ok((x, y))
}

fn wait_for_activation(
    deadline: Instant,
    cancelled: impl Fn() -> bool,
    mut poll: impl FnMut() -> Result<Option<WindowInfo>, String>,
) -> Result<WindowInfo, String> {
    loop {
        if cancelled() {
            return Err("Window activation cancelled".into());
        }
        if let Some(snapshot) = poll()? {
            if cancelled() {
                return Err("Window activation cancelled".into());
            }
            return Ok(snapshot);
        }
        if Instant::now() >= deadline {
            return Err("Windows denied activation or the selected window did not become foreground within two seconds".into());
        }
        thread::sleep(Duration::from_millis(8));
    }
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;
