use std::{
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Mouse, Settings};
use schemars::JsonSchema;
use serde::Serialize;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::motion::{plan_motion, validate_position};

pub(crate) fn system_mouse() -> Result<Enigo, String> {
    #[cfg(windows)]
    use_physical_pixels()?;
    // shortcut: Enigo's macOS scaling and Linux display bounds need fixes before broader display support.
    Enigo::new(&Settings {
        open_prompt_to_get_permissions: false,
        ..Settings::default()
    })
    .map_err(|error| {
        format!("Cannot initialize OS input: {error}. Check desktop access and permissions.")
    })
}

#[cfg(windows)]
fn use_physical_pixels() -> Result<(), String> {
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    // SAFETY: the documented constant changes only this dedicated input thread's DPI context.
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if previous.is_null() {
        return Err(format!(
            "Cannot enable physical mouse coordinates: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub(crate) struct Position {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy)]
pub(crate) enum Operation {
    Position,
    Move {
        x: i32,
        y: i32,
        duration_ms: Option<u64>,
    },
    Click(Button),
    Scroll {
        amount: i32,
        axis: Axis,
    },
}

struct Request {
    operation: Operation,
    cancelled: CancellationToken,
    reply: oneshot::Sender<Result<Position, String>>,
}

#[derive(Clone)]
pub(crate) struct MouseClient {
    sender: SyncSender<Request>,
    shutdown: CancellationToken,
}

pub(crate) struct InputWorker {
    thread: Option<JoinHandle<()>>,
    shutdown: CancellationToken,
}

impl MouseClient {
    pub(crate) fn spawn<F, M>(factory: F) -> std::io::Result<(Self, InputWorker)>
    where
        F: FnOnce() -> Result<M, String> + Send + 'static,
        M: Mouse + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel::<Request>(1);
        let shutdown = CancellationToken::new();
        let stopped = shutdown.clone();
        let thread = thread::Builder::new()
            .name("kmm-input".into())
            .spawn(move || {
                let mut mouse = factory();
                if let Err(error) = &mouse {
                    eprintln!("{error}");
                }
                while !stopped.is_cancelled() {
                    let request = match receiver.recv_timeout(Duration::from_millis(8)) {
                        Ok(request) => request,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let cancelled = || {
                        stopped.is_cancelled()
                            || request.cancelled.is_cancelled()
                            || request.reply.is_closed()
                    };
                    let result = match &mut mouse {
                        Ok(mouse) => perform(mouse, request.operation, cancelled),
                        Err(error) => Err(error.clone()),
                    };
                    let _ = request.reply.send(result);
                }
            })?;
        Ok((
            Self {
                sender,
                shutdown: shutdown.clone(),
            },
            InputWorker {
                thread: Some(thread),
                shutdown,
            },
        ))
    }

    pub(crate) async fn execute(
        &self,
        operation: Operation,
        cancelled: CancellationToken,
    ) -> Result<Position, String> {
        if self.shutdown.is_cancelled() || cancelled.is_cancelled() {
            return Err("Mouse operation cancelled".into());
        }
        let (reply, response) = oneshot::channel();
        self.sender
            .try_send(Request {
                operation,
                cancelled,
                reply,
            })
            .map_err(|error| {
                match error {
                    TrySendError::Full(_) => {
                        "Mouse worker is busy; retry after the current operation"
                    }
                    TrySendError::Disconnected(_) => "Mouse worker is unavailable",
                }
                .to_string()
            })?;
        response
            .await
            .map_err(|_| "Mouse worker stopped".to_string())?
    }
}

impl InputWorker {
    pub(crate) fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }
}

impl Drop for InputWorker {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("Mouse worker terminated unexpectedly");
        }
    }
}

fn perform(
    mouse: &mut impl Mouse,
    operation: Operation,
    cancelled: impl Fn() -> bool,
) -> Result<Position, String> {
    let check_cancelled = || {
        if cancelled() {
            Err("Mouse operation cancelled".to_string())
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let display = mouse.main_display().map_err(|error| error.to_string())?;
    validate_position((0, 0), display)?;
    let start = mouse.location().map_err(|error| error.to_string())?;
    if !matches!(operation, Operation::Position) {
        validate_position(start, display)?;
    }
    check_cancelled()?;
    match operation {
        Operation::Position => {}
        Operation::Move { x, y, duration_ms } => {
            let steps = plan_motion(start, (x, y), display, duration_ms)?;
            let began = Instant::now();
            for step in steps.into_iter().skip(1) {
                let deadline = began + step.at;
                while Instant::now() < deadline {
                    check_cancelled()?;
                    thread::sleep(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(8)),
                    );
                }
                check_cancelled()?;
                mouse
                    .move_mouse(step.x, step.y, Coordinate::Abs)
                    .map_err(|error| error.to_string())?;
            }
        }
        Operation::Click(button) => {
            let pressed = mouse.button(button, Direction::Press);
            // A failed OS call may still have pressed the button, so always release it.
            let released = mouse.button(button, Direction::Release);
            if released.is_err() {
                let _ = mouse.button(button, Direction::Release);
            }
            pressed.map_err(|error| error.to_string())?;
            released.map_err(|error| error.to_string())?;
        }
        Operation::Scroll { amount, axis } => {
            if !(-100..=100).contains(&amount) {
                return Err("Scroll amount must be between -100 and 100 wheel steps".into());
            }
            for _ in 0..amount.unsigned_abs() {
                check_cancelled()?;
                mouse
                    .scroll(amount.signum(), axis)
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    check_cancelled()?;
    let (x, y) = if matches!(operation, Operation::Move { .. }) {
        mouse.location().map_err(|error| error.to_string())?
    } else {
        start
    };
    Ok(Position {
        x,
        y,
        width: display.0,
        height: display.1,
    })
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
