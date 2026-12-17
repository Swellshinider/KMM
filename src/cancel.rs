use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Shared cancellation flag toggled by Ctrl+C, Ctrl+Alt+F9, or tests.
#[derive(Clone, Default)]
pub(crate) struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg_attr(not(windows), allow(dead_code))] // only the Windows Ctrl+C/hotkey handlers and tests cancel
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Sleeps for `duration` in small slices, returning early if `cancel` is triggered.
pub(crate) fn sleep_cancellable(duration: Duration, cancel: &CancelFlag) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    if duration.is_zero() {
        return Ok(());
    }
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        thread::sleep(
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(8)),
        );
    }
    if cancel.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    Ok(())
}
