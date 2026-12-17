use std::{
    ptr,
    sync::{Mutex, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::Duration,
};

use windows_sys::Win32::{
    System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler},
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_F9,
        },
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    },
};

use crate::cancel::CancelFlag;

static CONSOLE_CANCEL: OnceLock<Mutex<Option<CancelFlag>>> = OnceLock::new();

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
    if (ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT)
        && let Some(slot) = CONSOLE_CANCEL.get()
        && let Ok(guard) = slot.lock()
        && let Some(flag) = guard.as_ref()
    {
        flag.cancel();
        return 1;
    }
    0
}

/// Installs a Windows console Ctrl+C/Ctrl+Break handler that flips `CancelFlag`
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

/// Registers global `Ctrl+Alt+F9` emergency stop on a dedicated thread.
pub(crate) struct HotkeyGuard {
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
                            eprintln!("ERR: Emergency stop (Ctrl+Alt+F9) triggered.");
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
