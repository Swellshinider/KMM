use std::{
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(any(windows, test))]
use enigo::Key;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Keyboard, Mouse, Settings};
use schemars::JsonSchema;
use serde::Serialize;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
use crate::native::ContentGeometry;
#[cfg(any(windows, test))]
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use crate::motion::{Rect, plan_motion, validate_position};
use enigo::InputResult;

/// A mouse and keyboard that know the area the cursor may move in.
pub(crate) trait Desktop: Mouse + Keyboard {
    /// Bounding rectangle of all addressable pixels, in physical desktop coordinates.
    fn desktop(&self) -> InputResult<Rect> {
        let (width, height) = self.main_display()?;
        Ok(Rect::at_origin(width, height))
    }

    /// Whether `point` lies on a display; the desktop rectangle may contain gaps.
    fn on_screen(&self, point: (i32, i32)) -> bool {
        self.desktop().is_ok_and(|desktop| desktop.contains(point))
    }
}

#[cfg(not(windows))]
impl Desktop for Enigo {}

#[cfg(windows)]
pub(crate) type SystemMouse = crate::system_mouse::SystemMouse;
#[cfg(not(windows))]
pub(crate) type SystemMouse = Enigo;

pub(crate) fn system_mouse() -> Result<SystemMouse, String> {
    #[cfg(windows)]
    use_physical_pixels()?;
    // shortcut: macOS scaling and Linux display bounds still assume the main display only.
    let enigo = Enigo::new(&Settings {
        open_prompt_to_get_permissions: false,
        ..Settings::default()
    })
    .map_err(|error| {
        format!("Cannot initialize OS input: {error}. Check desktop access and permissions.")
    })?;
    #[cfg(windows)]
    let enigo = crate::system_mouse::SystemMouse(enigo);
    Ok(enigo)
}

#[cfg(windows)]
pub(crate) fn use_physical_pixels() -> Result<(), String> {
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
    /// Primary display size, kept for older clients.
    pub width: i32,
    pub height: i32,
    /// Every pixel the cursor can address; the origin is negative when a monitor is left of or above the primary.
    pub desktop: Rect,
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

/// The only keys KMM can send; a closed set keeps browser input auditable.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keystroke {
    SelectAll,
    FocusAddressBar,
    NextTab,
    Enter,
    Delete,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Typed {
    Key(Keystroke),
    Text(String),
}

struct Request {
    operation: Operation,
    cancelled: CancellationToken,
    reply: oneshot::Sender<Result<Position, String>>,
}

enum Work {
    Input(Request),
    #[cfg(any(windows, test))]
    Transaction(TransactionRequest),
}

#[cfg(any(windows, test))]
struct TransactionRequest {
    commands: mpsc::Receiver<TransactionCommand>,
    cancelled: CancellationToken,
    deadline: Instant,
    ready: oneshot::Sender<Result<(), String>>,
    click_state: Arc<AtomicU8>,
}

#[cfg(any(windows, test))]
enum TransactionCommand {
    Execute {
        operation: Operation,
        #[cfg(windows)]
        guard: Option<ContentGeometry>,
        reply: oneshot::Sender<Result<Position, String>>,
    },
    #[cfg(windows)]
    Type {
        input: Typed,
        guard: ContentGeometry,
        reply: oneshot::Sender<Result<(), String>>,
    },
    #[cfg(windows)]
    Geometry {
        pid: u32,
        target: crate::desktop::WindowTarget,
        reply: oneshot::Sender<Result<ContentGeometry, String>>,
    },
    #[cfg(windows)]
    Activate {
        target: crate::desktop::WindowTarget,
        reply: oneshot::Sender<Result<crate::desktop::WindowInfo, String>>,
    },
    #[cfg(windows)]
    MoveWindowToPrimary {
        target: crate::desktop::WindowTarget,
        reply: oneshot::Sender<Result<crate::desktop::WindowInfo, String>>,
    },
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClickState {
    NotSent,
    Unknown,
    Sent,
}

/// Dropping the lease stops its pending input before the next queued request runs.
#[cfg(any(windows, test))]
pub(crate) struct MouseTransaction {
    commands: SyncSender<TransactionCommand>,
    cancelled: CancellationToken,
    shutdown: CancellationToken,
    deadline: Instant,
    click_state: Arc<AtomicU8>,
}

#[derive(Clone)]
pub(crate) struct MouseClient {
    sender: SyncSender<Work>,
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
        M: Desktop + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel::<Work>(1);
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
                    let work = match receiver.recv_timeout(Duration::from_millis(8)) {
                        Ok(request) => request,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    match work {
                        Work::Input(request) => {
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
                        #[cfg(any(windows, test))]
                        Work::Transaction(request) => {
                            run_transaction(&mut mouse, request, &stopped)
                        }
                    }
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
            .try_send(Work::Input(Request {
                operation,
                cancelled,
                reply,
            }))
            .map_err(queue_error)?;
        response
            .await
            .map_err(|_| "Mouse worker stopped".to_string())?
    }

    #[cfg(any(windows, test))]
    pub(crate) fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    #[cfg(any(windows, test))]
    pub(crate) async fn transaction(
        &self,
        cancelled: CancellationToken,
    ) -> Result<MouseTransaction, String> {
        self.transaction_until(cancelled, Instant::now() + Duration::from_secs(10))
            .await
    }

    #[cfg(any(windows, test))]
    async fn transaction_until(
        &self,
        cancelled: CancellationToken,
        deadline: Instant,
    ) -> Result<MouseTransaction, String> {
        if self.shutdown.is_cancelled() || cancelled.is_cancelled() {
            return Err("Mouse operation cancelled".into());
        }
        let cancelled = cancelled.child_token();
        let (commands, receiver) = mpsc::sync_channel(1);
        let click_state = Arc::new(AtomicU8::new(0));
        let lease = MouseTransaction {
            commands,
            cancelled: cancelled.clone(),
            shutdown: self.shutdown.clone(),
            deadline,
            click_state: click_state.clone(),
        };
        let (ready, response) = oneshot::channel();
        self.sender
            .try_send(Work::Transaction(TransactionRequest {
                commands: receiver,
                cancelled,
                deadline,
                ready,
                click_state,
            }))
            .map_err(queue_error)?;
        lease.receive(response).await?;
        Ok(lease)
    }
}

fn queue_error<T>(error: TrySendError<T>) -> String {
    match error {
        TrySendError::Full(_) => "Mouse worker is busy; retry after the current operation",
        TrySendError::Disconnected(_) => "Mouse worker is unavailable",
    }
    .into()
}

#[cfg(any(windows, test))]
impl MouseTransaction {
    async fn receive<T>(
        &self,
        response: oneshot::Receiver<Result<T, String>>,
    ) -> Result<T, String> {
        tokio::select! {
            result = response => result.map_err(|_| "Mouse transaction stopped".to_string())?,
            () = self.cancelled.cancelled() => Err("Mouse operation cancelled".into()),
            () = self.shutdown.cancelled() => Err("Mouse operation cancelled".into()),
            () = tokio::time::sleep_until(self.deadline.into()) => {
                self.cancelled.cancel();
                Err("Mouse transaction deadline exceeded".into())
            }
        }
    }

    pub(crate) async fn execute(&mut self, operation: Operation) -> Result<Position, String> {
        let (reply, response) = oneshot::channel();
        self.commands
            .try_send(TransactionCommand::Execute {
                operation,
                #[cfg(windows)]
                guard: None,
                reply,
            })
            .map_err(queue_error)?;
        self.receive(response).await
    }

    #[cfg(windows)]
    pub(crate) async fn execute_guarded(
        &mut self,
        operation: Operation,
        guard: ContentGeometry,
    ) -> Result<Position, String> {
        let (reply, response) = oneshot::channel();
        self.commands
            .try_send(TransactionCommand::Execute {
                operation,
                guard: Some(guard),
                reply,
            })
            .map_err(queue_error)?;
        self.receive(response).await
    }

    /// Sends keys only while `guard`'s browser window stays foreground and unchanged.
    #[cfg(windows)]
    pub(crate) async fn type_guarded(
        &mut self,
        input: Typed,
        guard: ContentGeometry,
    ) -> Result<(), String> {
        let (reply, response) = oneshot::channel();
        self.commands
            .try_send(TransactionCommand::Type {
                input,
                guard,
                reply,
            })
            .map_err(queue_error)?;
        self.receive(response).await
    }

    #[cfg(windows)]
    pub(crate) async fn geometry(
        &mut self,
        pid: u32,
        target: crate::desktop::WindowTarget,
    ) -> Result<ContentGeometry, String> {
        let (reply, response) = oneshot::channel();
        self.commands
            .try_send(TransactionCommand::Geometry { pid, target, reply })
            .map_err(queue_error)?;
        self.receive(response).await
    }

    #[cfg(windows)]
    pub(crate) async fn activate(
        &mut self,
        target: crate::desktop::WindowTarget,
    ) -> Result<crate::desktop::WindowInfo, String> {
        let (reply, response) = oneshot::channel();
        self.commands
            .try_send(TransactionCommand::Activate { target, reply })
            .map_err(queue_error)?;
        self.receive(response).await
    }

    pub(crate) fn click_state(&self) -> ClickState {
        match self.click_state.load(Ordering::Acquire) {
            0 => ClickState::NotSent,
            2 => ClickState::Sent,
            _ => ClickState::Unknown,
        }
    }

    #[cfg(windows)]
    pub(crate) async fn move_window_to_primary(
        &mut self,
        target: crate::desktop::WindowTarget,
    ) -> Result<crate::desktop::WindowInfo, String> {
        let (reply, response) = oneshot::channel();
        self.commands
            .try_send(TransactionCommand::MoveWindowToPrimary { target, reply })
            .map_err(queue_error)?;
        self.receive(response).await
    }
}

#[cfg(any(windows, test))]
impl Drop for MouseTransaction {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}

#[cfg(any(windows, test))]
fn run_transaction<M: Desktop>(
    mouse: &mut Result<M, String>,
    request: TransactionRequest,
    shutdown: &CancellationToken,
) {
    let cancelled = || {
        shutdown.is_cancelled()
            || request.cancelled.is_cancelled()
            || Instant::now() >= request.deadline
    };
    let mouse = match mouse {
        Ok(mouse) if !cancelled() => mouse,
        Ok(_) => {
            let _ = request.ready.send(Err("Mouse operation cancelled".into()));
            return;
        }
        Err(error) => {
            let _ = request.ready.send(Err(error.clone()));
            return;
        }
    };
    if request.ready.send(Ok(())).is_err() {
        return;
    }
    #[cfg(windows)]
    let mut last_target: Option<(ContentGeometry, (i32, i32))> = None;
    #[cfg(windows)]
    let mut window_target: Option<crate::desktop::WindowTarget> = None;
    while !cancelled() {
        let command = match request.commands.recv_timeout(Duration::from_millis(8)) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match command {
            TransactionCommand::Execute {
                operation,
                #[cfg(windows)]
                guard,
                reply,
            } => {
                let stopped = || cancelled() || reply.is_closed();
                #[cfg(windows)]
                let point = match operation {
                    Operation::Move { x, y, .. } => Some((x, y)),
                    Operation::Click(_) | Operation::Scroll { .. } => last_target
                        .filter(|(previous, _)| Some(*previous) == guard)
                        .map(|(_, point)| point),
                    _ => None,
                };
                let verify = || {
                    #[cfg(windows)]
                    if let Some(guard) = guard {
                        window_target
                            .as_ref()
                            .ok_or("A guarded operation requires a selected window")?
                            .verify()?;
                        guard.verify(point)?;
                        if matches!(operation, Operation::Click(_) | Operation::Scroll { .. }) {
                            let point = point.ok_or(
                                "A guarded click or scroll requires a preceding guarded move",
                            )?;
                            if crate::native::cursor_position()? != point {
                                return Err("Cursor moved after target validation".into());
                            }
                        }
                    }
                    Ok(())
                };
                let result = perform_checked(
                    mouse,
                    operation,
                    stopped,
                    verify,
                    Some(&request.click_state),
                );
                #[cfg(windows)]
                if let (Ok(_), Some(guard), Operation::Move { x, y, .. }) =
                    (&result, guard, operation)
                {
                    last_target = Some((guard, (x, y)));
                }
                let _ = reply.send(result);
            }
            #[cfg(windows)]
            TransactionCommand::Type {
                input,
                guard,
                reply,
            } => {
                let stopped = || cancelled() || reply.is_closed();
                let verify = || {
                    window_target
                        .as_ref()
                        .ok_or("Keyboard input requires a selected window")?
                        .verify()?;
                    guard.verify(None)
                };
                let result = type_checked(mouse, &input, stopped, verify, &request.click_state);
                let _ = reply.send(result);
            }
            #[cfg(windows)]
            TransactionCommand::Geometry { pid, target, reply } => {
                let result = if cancelled() || reply.is_closed() {
                    Err("Mouse operation cancelled".into())
                } else {
                    target
                        .verify()
                        .and_then(|()| crate::native::ContentGeometry::read(pid, target.hwnd))
                };
                if result.is_ok() {
                    window_target = Some(target);
                    last_target = None;
                }
                let _ = reply.send(result);
            }
            #[cfg(windows)]
            TransactionCommand::Activate { target, reply } => {
                let result = crate::desktop::activate(&target, || cancelled() || reply.is_closed());
                last_target = None;
                window_target = None;
                let _ = reply.send(result);
            }
            #[cfg(windows)]
            TransactionCommand::MoveWindowToPrimary { target, reply } => {
                let result =
                    crate::desktop::move_to_primary(&target, || cancelled() || reply.is_closed());
                last_target = None;
                window_target = None;
                let _ = reply.send(result);
            }
        }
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
    mouse: &mut impl Desktop,
    operation: Operation,
    cancelled: impl Fn() -> bool,
) -> Result<Position, String> {
    perform_checked(mouse, operation, cancelled, || Ok(()), None)
}

fn perform_checked(
    mouse: &mut impl Desktop,
    operation: Operation,
    cancelled: impl Fn() -> bool,
    verify: impl Fn() -> Result<(), String>,
    #[cfg(any(windows, test))] click_state: Option<&AtomicU8>,
    #[cfg(not(any(windows, test)))] _click_state: Option<&()>,
) -> Result<Position, String> {
    let check_cancelled = || {
        if cancelled() {
            Err("Mouse operation cancelled".to_string())
        } else {
            verify()
        }
    };
    check_cancelled()?;
    let display = mouse.main_display().map_err(|error| error.to_string())?;
    let desktop = mouse.desktop().map_err(|error| error.to_string())?;
    validate_position((desktop.x, desktop.y), desktop)?;
    let start = mouse.location().map_err(|error| error.to_string())?;
    if !matches!(operation, Operation::Position) {
        validate_position(start, desktop)?;
        if !mouse.on_screen(start) {
            return Err("Cursor is not on a display".into());
        }
    }
    check_cancelled()?;
    match operation {
        Operation::Position => {}
        Operation::Move { x, y, duration_ms } => {
            validate_position((x, y), desktop)?;
            if !mouse.on_screen((x, y)) {
                return Err("Position must be on a display".into());
            }
            // ponytail: intermediate samples may cross a gap between monitors; Windows clamps them
            // and the validated target is always the last step. Route around gaps if that matters.
            let steps = plan_motion(start, (x, y), desktop, duration_ms)?;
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
            #[cfg(any(windows, test))]
            if let Some(state) = click_state {
                state.store(1, Ordering::Release);
            }
            let pressed = mouse.button(button, Direction::Press);
            // A failed OS call may still have pressed the button, so always release it.
            let released = mouse.button(button, Direction::Release);
            if released.is_err() {
                let _ = mouse.button(button, Direction::Release);
            }
            pressed.map_err(|error| error.to_string())?;
            released.map_err(|error| error.to_string())?;
            #[cfg(any(windows, test))]
            if let Some(state) = click_state {
                state.store(2, Ordering::Release);
            }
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
        desktop,
    })
}

/// Holds Ctrl around `key` and always releases it, as clicks always release the button.
#[cfg(any(windows, test))]
fn chord(keyboard: &mut impl Keyboard, key: Key) -> Result<(), String> {
    let pressed = keyboard.key(Key::Control, Direction::Press);
    let clicked = if pressed.is_ok() {
        keyboard.key(key, Direction::Click)
    } else {
        Ok(())
    };
    let released = keyboard.key(Key::Control, Direction::Release);
    if released.is_err() {
        let _ = keyboard.key(Key::Control, Direction::Release);
    }
    pressed
        .and(clicked)
        .and(released)
        .map_err(|error| error.to_string())
}

#[cfg(any(windows, test))]
fn letter(c: char) -> Key {
    #[cfg(windows)]
    return match c {
        'a' => Key::A,
        _ => Key::L,
    };
    #[cfg(not(windows))]
    Key::Unicode(c)
}

/// Sends keys one at a time, re-checking cancellation and the window before each.
///
/// `state` ends at 2 (sent) only when everything was delivered, and stays 1 (unknown) after a
/// partial send, because already-delivered keys cannot be taken back.
#[cfg(any(windows, test))]
fn type_checked(
    keyboard: &mut impl Keyboard,
    input: &Typed,
    cancelled: impl Fn() -> bool,
    verify: impl Fn() -> Result<(), String>,
    state: &AtomicU8,
) -> Result<(), String> {
    let check = || {
        if cancelled() {
            Err("Mouse operation cancelled".to_string())
        } else {
            verify()
        }
    };
    if let Typed::Text(text) = input
        && text.chars().any(char::is_control)
    {
        return Err("Text must not contain control characters".into());
    }
    check()?;
    state.store(1, Ordering::Release);
    match input {
        Typed::Key(key) => {
            let result = match key {
                Keystroke::SelectAll => chord(keyboard, letter('a')),
                Keystroke::FocusAddressBar => chord(keyboard, letter('l')),
                Keystroke::NextTab => chord(keyboard, Key::PageDown),
                Keystroke::Enter => keyboard
                    .key(Key::Return, Direction::Click)
                    .map_err(|e| e.to_string()),
                Keystroke::Delete => keyboard
                    .key(Key::Delete, Direction::Click)
                    .map_err(|e| e.to_string()),
            };
            result?;
        }
        Typed::Text(text) => {
            let mut buffer = [0; 4];
            for c in text.chars() {
                check()?;
                keyboard
                    .text(c.encode_utf8(&mut buffer))
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    state.store(2, Ordering::Release);
    Ok(())
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
