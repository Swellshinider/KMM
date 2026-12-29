use std::{
    ptr,
    sync::{Mutex, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::Duration,
};

use windows_sys::Win32::{
    System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
            VK_CONTROL, VK_F9, VK_MENU,
        },
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    },
};

use crate::cancel::CancelFlag;

static CONSOLE_CANCEL: OnceLock<Mutex<Option<CancelFlag>>> = OnceLock::new();

/// Windows ends the process when a close handler returns, or after about 5 s; this leaves the
/// main thread time to release held input.
const CLOSE_GRACE: Duration = Duration::from_secs(4);

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
    if !matches!(
        ctrl_type,
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT
    ) {
        return 0;
    }
    // The lock is released before any wait, so the guard can still be dropped.
    let flag = CONSOLE_CANCEL
        .get()
        .and_then(|slot| slot.lock().ok()?.clone());
    let Some(flag) = flag else {
        return 0;
    };
    flag.cancel();
    if ctrl_type == CTRL_CLOSE_EVENT {
        thread::sleep(CLOSE_GRACE);
    }
    1
}

/// Installs a Windows console Ctrl+C/Ctrl+Break/close handler that flips `CancelFlag`
/// so in-flight mouse/keyboard actions release buttons and exit cleanly.
pub(crate) struct ConsoleCtrlGuard;

impl ConsoleCtrlGuard {
    pub(crate) fn install(cancel: CancelFlag) -> Option<Self> {
        let slot = CONSOLE_CANCEL.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(cancel);
        }
        // SAFETY: `console_ctrl_handler` is a valid static system callback.
        if unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), 1) } != 0 {
            Some(Self)
        } else {
            if let Ok(mut guard) = slot.lock() {
                *guard = None;
            }
            None
        }
    }
}

impl Drop for ConsoleCtrlGuard {
    fn drop(&mut self) {
        // SAFETY: balances the matching `SetConsoleCtrlHandler(..., 1)` call.
        unsafe {
            SetConsoleCtrlHandler(Some(console_ctrl_handler), 0);
        }
        if let Some(slot) = CONSOLE_CANCEL.get()
            && let Ok(mut guard) = slot.lock()
        {
            *guard = None;
        }
    }
}

/// Registers global `Ctrl+Alt+F9` emergency stop on a dedicated thread. Only one process can
/// register it (a session holds it for its whole life), so the others watch the key state.
pub(crate) struct HotkeyGuard {
    /// False when another process holds the hotkey and only the key state is watched.
    pub(crate) registered: bool,
    stop: CancelFlag,
    thread: Option<JoinHandle<()>>,
}

impl HotkeyGuard {
    pub(crate) fn start(shutdown: CancelFlag) -> Result<Self, String> {
        let stop = CancelFlag::new();
        let stopped = stop.clone();
        let (ready, response) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("kmm-stop-hotkey".into())
            .spawn(move || {
                const ID: i32 = 1;
                // SAFETY: no HWND registers the key to this thread; unregistration happens on the same thread.
                let registered = unsafe {
                    RegisterHotKey(
                        ptr::null_mut(),
                        ID,
                        MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                        u32::from(VK_F9),
                    )
                } != 0;
                let _ = ready.send(registered);
                let trigger = || {
                    shutdown.cancel();
                    eprintln!("ERR: Emergency stop (Ctrl+Alt+F9) triggered.");
                };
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
                            trigger();
                        }
                    }
                    // SAFETY: read-only query of the keyboard state.
                    let down = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
                    if !registered && down(VK_CONTROL) && down(VK_MENU) && down(VK_F9) {
                        trigger();
                    }
                    thread::sleep(Duration::from_millis(8));
                }
                if registered {
                    // SAFETY: this thread owns the registration.
                    unsafe {
                        UnregisterHotKey(ptr::null_mut(), ID);
                    }
                }
            })
            .map_err(|error| format!("Cannot start emergency stop: {error}"))?;
        let Ok(registered) = response.recv() else {
            let _ = thread.join();
            return Err("Emergency-stop thread failed during startup".into());
        };
        Ok(Self {
            registered,
            stop,
            thread: Some(thread),
        })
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
