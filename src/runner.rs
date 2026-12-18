use std::{
    path::Path,
    time::{Duration, Instant},
};

use enigo::{Axis, Button};
use serde::Serialize;

use crate::{
    cancel::{CancelFlag, sleep_cancellable},
    input::{Desktop, InputEngine, parse_key_combo},
    schema::{
        ActionSpec, AutomationFile, CropSpec, ExecutionMode, MAX_DELAY_MS, MAX_WAIT_MS,
        MouseButton, normalize_app_id,
    },
    typing::DEFAULT_HUMAN_CHAR_DELAY_MS,
    window_ops::{FOCUS_DENIED, SnapSlot, WindowOp, WindowState, snap_path},
};

pub(crate) const DEFAULT_BATCH_DELAY_MS: u64 = 50;
/// Pause after each docked step so Snap Assist can appear before the next focus request.
const SNAP_SETTLE: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 400 });
/// How long a key press may take to show its result (read-only polling, generous for slow PCs).
const STATE_WAIT: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5_000 });
/// Attempts for the idempotent foreground request before each key; keys are never re-sent.
const FOCUS_ATTEMPTS: u32 = 5;
/// Snap Assist can grab the foreground right after a successful focus; the target must still
/// own it after this pause before a key is sent.
const FOCUS_STABLE: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 150 });

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    DefaultPrimary,
    Monitor(u32),
    App(String),
    Abs,
}

impl Target {
    pub(crate) fn from_optional(
        monitor: Option<u32>,
        app: Option<&str>,
        abs: Option<bool>,
    ) -> Option<Self> {
        if abs.unwrap_or(false) {
            Some(Self::Abs)
        } else if let Some(app) = app {
            Some(Self::App(
                normalize_app_id(app).unwrap_or_else(|_| app.to_string()),
            ))
        } else {
            monitor.map(Self::Monitor)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ScreenshotResult {
    pub output: String,
    pub target: String,
    pub width: u32,
    pub height: u32,
    pub scale_x: f64,
    pub scale_y: f64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StepTrace {
    pub action: String,
    pub compact: String,
    pub verbose: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RunSummary {
    pub completed: usize,
    pub total: usize,
    pub elapsed_ms: u64,
    pub steps: Vec<StepTrace>,
}

#[derive(Debug, Clone)]
pub(crate) struct RunError {
    pub message: String,
    pub cancelled: bool,
}

pub(crate) trait PlatformBackend {
    fn resolve_monitor(&self, id: u32) -> Result<ResolvedRect, String>;
    fn resolve_app(&self, id: &str) -> Result<ResolvedRect, String>;
    fn focus_app(&self, id: &str, cancel: &CancelFlag) -> Result<String, String>;
    fn window_state(&self, id: &str) -> Result<WindowState, String>;
    fn is_foreground(&self, id: &str) -> Result<bool, String>;
    /// Minimize, maximize, restore, or resize; returns the settled state.
    fn window_op(
        &self,
        id: &str,
        op: WindowOp,
        size: Option<[u32; 2]>,
        cancel: &CancelFlag,
    ) -> Result<WindowState, String>;
    fn screenshot_app(
        &self,
        id: &str,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String>;
    fn screenshot_monitor(
        &self,
        id: u32,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String>;
}

#[cfg(windows)]
pub(crate) struct WindowsBackend;

#[cfg(windows)]
impl PlatformBackend for WindowsBackend {
    fn resolve_monitor(&self, id: u32) -> Result<ResolvedRect, String> {
        let list = crate::desktop::list_monitors()?;
        let mon = list.by_id(id)?;
        Ok(ResolvedRect {
            x: mon.bounds.x,
            y: mon.bounds.y,
            width: mon.bounds.width,
            height: mon.bounds.height,
            label: format!("monitor:{}", mon.id),
        })
    }

    fn resolve_app(&self, id: &str) -> Result<ResolvedRect, String> {
        let monitors = crate::desktop::list_monitors()?;
        let target = crate::desktop::resolve_window(id)?;
        let info = target.snapshot(&monitors)?;
        if info.minimized {
            return Err(format!("Window {} is minimized; focus it first", target.id));
        }
        Ok(ResolvedRect {
            x: info.bounds.x,
            y: info.bounds.y,
            width: info.bounds.width,
            height: info.bounds.height,
            label: format!("app:{}", target.id),
        })
    }

    fn focus_app(&self, id: &str, cancel: &CancelFlag) -> Result<String, String> {
        let target = crate::desktop::resolve_window(id)?;
        let info = crate::desktop::focus_window(&target, cancel)?;
        Ok(info.id)
    }

    fn window_state(&self, id: &str) -> Result<WindowState, String> {
        crate::desktop::window_state(&crate::desktop::resolve_window(id)?)
    }

    fn is_foreground(&self, id: &str) -> Result<bool, String> {
        let target = crate::desktop::resolve_window(id)?;
        Ok(target
            .snapshot(&crate::desktop::list_monitors()?)?
            .foreground)
    }

    fn window_op(
        &self,
        id: &str,
        op: WindowOp,
        size: Option<[u32; 2]>,
        cancel: &CancelFlag,
    ) -> Result<WindowState, String> {
        let target = crate::desktop::resolve_window(id)?;
        crate::desktop::apply_window_op(&target, op, size, cancel)
    }

    fn screenshot_app(
        &self,
        id: &str,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        let monitors = crate::desktop::list_monitors()?;
        let target = crate::desktop::resolve_window(id)?;
        let meta = crate::capture::capture_window_to_file(
            &target,
            &monitors,
            output,
            crop.map(Into::into),
            max_size,
            cancel,
        )?;
        Ok(ScreenshotResult {
            output: meta.output,
            target: meta.target,
            width: meta.width,
            height: meta.height,
            scale_x: meta.scale_x,
            scale_y: meta.scale_y,
        })
    }

    fn screenshot_monitor(
        &self,
        id: u32,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        let monitors = crate::desktop::list_monitors()?;
        let mon = monitors.by_id(id)?;
        let meta = crate::capture::capture_monitor_to_file(
            mon,
            output,
            crop.map(Into::into),
            max_size,
            cancel,
        )?;
        Ok(ScreenshotResult {
            output: meta.output,
            target: meta.target,
            width: meta.width,
            height: meta.height,
            scale_x: meta.scale_x,
            scale_y: meta.scale_y,
        })
    }
}

#[cfg(not(windows))]
pub(crate) struct UnsupportedBackend;

#[cfg(not(windows))]
impl PlatformBackend for UnsupportedBackend {
    fn resolve_monitor(&self, _id: u32) -> Result<ResolvedRect, String> {
        Err("Monitor targeting currently requires Windows".into())
    }

    fn resolve_app(&self, _id: &str) -> Result<ResolvedRect, String> {
        Err("Window targeting currently requires Windows".into())
    }

    fn focus_app(&self, _id: &str, _cancel: &CancelFlag) -> Result<String, String> {
        Err("Window focus currently requires Windows".into())
    }

    fn window_state(&self, _id: &str) -> Result<WindowState, String> {
        Err("Window state currently requires Windows".into())
    }

    fn is_foreground(&self, _id: &str) -> Result<bool, String> {
        Err("Window state currently requires Windows".into())
    }

    fn window_op(
        &self,
        _id: &str,
        _op: WindowOp,
        _size: Option<[u32; 2]>,
        _cancel: &CancelFlag,
    ) -> Result<WindowState, String> {
        Err("Window management currently requires Windows".into())
    }

    fn screenshot_app(
        &self,
        _id: &str,
        _output: &Path,
        _crop: Option<CropSpec>,
        _max_size: Option<u32>,
        _cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        Err("Window screenshots currently require Windows".into())
    }

    fn screenshot_monitor(
        &self,
        _id: u32,
        _output: &Path,
        _crop: Option<CropSpec>,
        _max_size: Option<u32>,
        _cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        Err("Monitor screenshots currently require Windows".into())
    }
}

pub(crate) struct Runner<M: Desktop, B: PlatformBackend> {
    input: InputEngine<M>,
    backend: B,
}

impl<M: Desktop, B: PlatformBackend> Runner<M, B> {
    pub(crate) fn new(input: InputEngine<M>, backend: B) -> Self {
        Self { input, backend }
    }

    pub(crate) fn cursor_in_target(
        &self,
        target: &Target,
    ) -> Result<(i32, i32, i32, i32, String), String> {
        let pos = self.input.position()?;
        match target {
            Target::Abs => Ok((pos.x, pos.y, pos.x, pos.y, "abs".into())),
            Target::DefaultPrimary => {
                #[cfg(windows)]
                {
                    let rect = self.backend.resolve_monitor(1)?;
                    Ok((pos.x - rect.x, pos.y - rect.y, pos.x, pos.y, rect.label))
                }
                #[cfg(not(windows))]
                {
                    Ok((pos.x, pos.y, pos.x, pos.y, "monitor:1".into()))
                }
            }
            Target::Monitor(id) => {
                let rect = self.backend.resolve_monitor(*id)?;
                Ok((pos.x - rect.x, pos.y - rect.y, pos.x, pos.y, rect.label))
            }
            Target::App(id) => {
                let rect = self.backend.resolve_app(id)?;
                Ok((pos.x - rect.x, pos.y - rect.y, pos.x, pos.y, rect.label))
            }
        }
    }

    fn resolve_rect(&self, target: &Target) -> Result<Option<ResolvedRect>, String> {
        match target {
            Target::Abs => Ok(None),
            Target::DefaultPrimary => {
                #[cfg(windows)]
                {
                    self.backend.resolve_monitor(1).map(Some)
                }
                #[cfg(not(windows))]
                {
                    let pos = self.input.position()?;
                    Ok(Some(ResolvedRect {
                        x: 0,
                        y: 0,
                        width: pos.width.max(0) as u32,
                        height: pos.height.max(0) as u32,
                        label: "monitor:1".into(),
                    }))
                }
            }
            Target::Monitor(id) => self.backend.resolve_monitor(*id).map(Some),
            Target::App(id) => self.backend.resolve_app(id).map(Some),
        }
    }

    fn resolve_point(
        &self,
        point: [i32; 2],
        target: &Target,
    ) -> Result<(i32, i32, String), String> {
        let [x, y] = point;
        let Some(rect) = self.resolve_rect(target)? else {
            return Ok((x, y, "abs".into()));
        };
        if x < 0
            || y < 0
            || i64::from(x) >= i64::from(rect.width)
            || i64::from(y) >= i64::from(rect.height)
        {
            return Err(format!(
                "Coordinates ({x},{y}) are outside {} ({}x{})",
                rect.label, rect.width, rect.height
            ));
        }
        let vx = rect
            .x
            .checked_add(x)
            .ok_or("Resolved x coordinate overflow")?;
        let vy = rect
            .y
            .checked_add(y)
            .ok_or("Resolved y coordinate overflow")?;
        Ok((vx, vy, rect.label))
    }

    pub(crate) fn run_action(
        &mut self,
        action: &ActionSpec,
        base_target: &Target,
        base_mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<StepTrace, RunError> {
        let started = Instant::now();
        let res = self.exec_action(action, base_target, base_mode, cancel);
        match res {
            Ok((compact, verbose)) => Ok(StepTrace {
                action: action.name().into(),
                compact,
                verbose,
                elapsed_ms: started.elapsed().as_millis() as u64,
            }),
            Err(message) => Err(RunError {
                message,
                cancelled: cancel.is_cancelled(),
            }),
        }
    }

    fn window_action(
        &mut self,
        id: &str,
        op: WindowOp,
        size: Option<[u32; 2]>,
        slot: Option<SnapSlot>,
        cancel: &CancelFlag,
    ) -> Result<(WindowState, bool), String> {
        match op {
            WindowOp::Snap => self.snap_to(id, slot.ok_or("snap requires a slot")?.state(), cancel),
            WindowOp::Unsnap => self.snap_to(id, WindowState::Normal, cancel),
            _ => Ok((self.backend.window_op(id, op, size, cancel)?, true)),
        }
    }

    /// Walks the verified Win+Arrow path to `goal`. Each key goes to a freshly focused target
    /// and its result is checked before the next one; any mismatch fails without retrying.
    /// Returns the final state and whether the target owns the foreground again.
    fn snap_to(
        &mut self,
        id: &str,
        goal: WindowState,
        cancel: &CancelFlag,
    ) -> Result<(WindowState, bool), String> {
        let mut state = self.backend.window_state(id)?;
        if state == WindowState::Minimized {
            state = self
                .backend
                .window_op(id, WindowOp::Restore, None, cancel)?;
        }
        let path = snap_path(state, goal)?;
        for &(combo, expected) in &path {
            self.focus_with_retries(id, cancel)?;
            self.input.key_combo(&parse_key_combo(combo)?, cancel)?;
            self.await_state(id, expected, cancel)?;
            // Snap Assist opens a moment after docking and takes the foreground; let it appear
            // so the next focus request is not overridden by it.
            sleep_cancellable(SNAP_SETTLE, cancel)?;
        }
        // Snap Assist can take the foreground after docking. Handing it back is best effort
        // (Windows may deny it) and is reported to the caller; only cancellation aborts here.
        let mut foreground = true;
        if !path.is_empty() {
            foreground = self.backend.focus_app(id, cancel).is_ok();
            if !foreground && cancel.is_cancelled() {
                return Err("Window operation cancelled".into());
            }
        }
        let last = self.backend.window_state(id)?;
        if last != goal {
            return Err(format!("Window {id} ended {last}, expected {goal}"));
        }
        Ok((last, foreground))
    }

    /// Retries only a *denied* foreground request (idempotent, no side effects), up to
    /// `FOCUS_ATTEMPTS`, pausing so Snap Assist or a slow shell can settle. Anything else,
    /// such as a closed window, fails immediately.
    fn focus_with_retries(&self, id: &str, cancel: &CancelFlag) -> Result<(), String> {
        for attempt in 1..=FOCUS_ATTEMPTS {
            let reason = match self.backend.focus_app(id, cancel) {
                Ok(_) => {
                    sleep_cancellable(FOCUS_STABLE, cancel)?;
                    if self.backend.is_foreground(id)? {
                        return Ok(());
                    }
                    "the window lost the foreground right after it was focused".to_string()
                }
                Err(err) if err == FOCUS_DENIED && !cancel.is_cancelled() => err,
                Err(err) => return Err(err),
            };
            if attempt == FOCUS_ATTEMPTS {
                return Err(format!("{reason} (after {FOCUS_ATTEMPTS} attempts)"));
            }
            sleep_cancellable(SNAP_SETTLE, cancel)?;
        }
        Err("No focus attempts configured".into())
    }

    fn await_state(
        &self,
        id: &str,
        expected: WindowState,
        cancel: &CancelFlag,
    ) -> Result<(), String> {
        let deadline = Instant::now() + STATE_WAIT;
        loop {
            let actual = self.backend.window_state(id)?;
            if actual == expected {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Window {id} is {actual}, expected {expected} after the key press within {STATE_WAIT:?} (a window placed by hand on a slot reads as docked and may not follow the snap keys)"
                ));
            }
            sleep_cancellable(Duration::from_millis(30), cancel)?;
        }
    }

    fn exec_action(
        &mut self,
        action: &ActionSpec,
        base_target: &Target,
        base_mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<(String, String), String> {
        let effective_mode = action.mode().unwrap_or(base_mode);
        match action {
            ActionSpec::Focus { value } => {
                let id = self.backend.focus_app(value, cancel)?;
                Ok((format!("OK focused {id}"), format!("focus app:{id}")))
            }
            ActionSpec::Window {
                value,
                op,
                size,
                slot,
            } => {
                let id = normalize_app_id(value)?;
                let (state, foreground) = self.window_action(&id, *op, *size, *slot, cancel)?;
                let note = if foreground {
                    ""
                } else {
                    " (not foreground; run focus before further input)"
                };
                Ok((
                    format!("OK window {id} {state}{note}"),
                    format!("window app:{id} {} -> {state}{note}", op.as_str()),
                ))
            }
            ActionSpec::Move {
                value,
                duration_ms,
                monitor,
                app,
                abs,
                ..
            } => {
                let effective = Target::from_optional(*monitor, app.as_deref(), *abs)
                    .unwrap_or_else(|| base_target.clone());
                let (vx, vy, label) = self.resolve_point(*value, &effective)?;
                let pos = self
                    .input
                    .move_to(vx, vy, *duration_ms, effective_mode, cancel)?;
                Ok((
                    format!("OK moved {},{}", value[0], value[1]),
                    format!(
                        "move {},{} -> virtual={},{} ({label}, mode={})",
                        value[0],
                        value[1],
                        pos.x,
                        pos.y,
                        effective_mode.as_str()
                    ),
                ))
            }
            ActionSpec::Click {
                value,
                button,
                monitor,
                app,
                abs,
                ..
            } => {
                let btn: Button = button.unwrap_or(MouseButton::Left).into();
                if let Some(pt) = value {
                    let effective = Target::from_optional(*monitor, app.as_deref(), *abs)
                        .unwrap_or_else(|| base_target.clone());
                    let (vx, vy, label) = self.resolve_point(*pt, &effective)?;
                    self.input.move_to(vx, vy, None, effective_mode, cancel)?;
                    let pos = self.input.click(btn, cancel)?;
                    Ok((
                        format!("OK clicked {},{}", pt[0], pt[1]),
                        format!(
                            "click {:?} {},{} -> virtual={},{} ({label}, mode={})",
                            btn,
                            pt[0],
                            pt[1],
                            pos.x,
                            pos.y,
                            effective_mode.as_str()
                        ),
                    ))
                } else {
                    let pos = self.input.click(btn, cancel)?;
                    Ok((
                        "OK clicked".into(),
                        format!("click {:?} at virtual={},{}", btn, pos.x, pos.y),
                    ))
                }
            }
            ActionSpec::DoubleClick {
                value,
                button,
                monitor,
                app,
                abs,
                ..
            } => {
                let btn: Button = button.unwrap_or(MouseButton::Left).into();
                if let Some(pt) = value {
                    let effective = Target::from_optional(*monitor, app.as_deref(), *abs)
                        .unwrap_or_else(|| base_target.clone());
                    let (vx, vy, label) = self.resolve_point(*pt, &effective)?;
                    self.input.move_to(vx, vy, None, effective_mode, cancel)?;
                    let pos = self.input.double_click(btn, cancel)?;
                    Ok((
                        format!("OK double-clicked {},{}", pt[0], pt[1]),
                        format!(
                            "double-click {:?} {},{} -> virtual={},{} ({label}, mode={})",
                            btn,
                            pt[0],
                            pt[1],
                            pos.x,
                            pos.y,
                            effective_mode.as_str()
                        ),
                    ))
                } else {
                    let pos = self.input.double_click(btn, cancel)?;
                    Ok((
                        "OK double-clicked".into(),
                        format!("double-click {:?} at virtual={},{}", btn, pos.x, pos.y),
                    ))
                }
            }
            ActionSpec::MoveClick {
                value,
                button,
                duration_ms,
                delay_ms,
                monitor,
                app,
                abs,
                ..
            } => {
                let btn: Button = button.unwrap_or(MouseButton::Left).into();
                let effective = Target::from_optional(*monitor, app.as_deref(), *abs)
                    .unwrap_or_else(|| base_target.clone());
                let (vx, vy, label) = self.resolve_point(*value, &effective)?;
                if delay_ms.is_some_and(|ms| ms > MAX_DELAY_MS) {
                    return Err(format!("Delay must be <= {MAX_DELAY_MS} ms"));
                }
                self.input
                    .move_to(vx, vy, *duration_ms, effective_mode, cancel)?;
                if let Some(ms) = delay_ms {
                    sleep_cancellable(Duration::from_millis(*ms), cancel)?;
                }
                let pos = self.input.click(btn, cancel)?;
                Ok((
                    format!("OK move-clicked {},{}", value[0], value[1]),
                    format!(
                        "move-click {:?} {},{} -> virtual={},{} ({label}, mode={})",
                        btn,
                        value[0],
                        value[1],
                        pos.x,
                        pos.y,
                        effective_mode.as_str()
                    ),
                ))
            }
            ActionSpec::Hold {
                value,
                at,
                button,
                monitor,
                app,
                abs,
                ..
            } => {
                let btn: Button = button.unwrap_or(MouseButton::Left).into();
                let suffix = if let Some(pt) = at {
                    let effective = Target::from_optional(*monitor, app.as_deref(), *abs)
                        .unwrap_or_else(|| base_target.clone());
                    let (vx, vy, label) = self.resolve_point(*pt, &effective)?;
                    self.input.move_to(vx, vy, None, effective_mode, cancel)?;
                    format!(
                        " at {},{} ({label}, mode={})",
                        pt[0],
                        pt[1],
                        effective_mode.as_str()
                    )
                } else {
                    String::new()
                };
                let pos = self.input.hold(btn, *value, cancel)?;
                Ok((
                    format!("OK held {value}ms"),
                    format!(
                        "hold {:?} {value}ms{suffix} virtual={},{}",
                        btn, pos.x, pos.y
                    ),
                ))
            }
            ActionSpec::Drag {
                from,
                to,
                button,
                duration_ms,
                monitor,
                app,
                abs,
                ..
            } => {
                let btn: Button = button.unwrap_or(MouseButton::Left).into();
                let effective = Target::from_optional(*monitor, app.as_deref(), *abs)
                    .unwrap_or_else(|| base_target.clone());
                let (fx, fy, label) = self.resolve_point(*from, &effective)?;
                let (tx, ty, _) = self.resolve_point(*to, &effective)?;
                let pos = self.input.drag(
                    (fx, fy),
                    (tx, ty),
                    btn,
                    *duration_ms,
                    effective_mode,
                    cancel,
                )?;
                Ok((
                    format!("OK dragged {},{}->{},{}", from[0], from[1], to[0], to[1]),
                    format!(
                        "drag {:?} {},{}->{},{} -> virtual={},{} ({label}, mode={})",
                        btn,
                        from[0],
                        from[1],
                        to[0],
                        to[1],
                        pos.x,
                        pos.y,
                        effective_mode.as_str()
                    ),
                ))
            }
            ActionSpec::ScrollUp { value } => {
                let steps = i32::try_from(*value).map_err(|_| "Scroll steps overflow")?;
                // Enigo vertical scroll: negative = up on Windows/Linux/macOS.
                self.input.scroll(-steps, Axis::Vertical, cancel)?;
                Ok((
                    format!("OK scrolled up {value}"),
                    format!("scroll-up {value} steps"),
                ))
            }
            ActionSpec::ScrollDown { value } => {
                let steps = i32::try_from(*value).map_err(|_| "Scroll steps overflow")?;
                self.input.scroll(steps, Axis::Vertical, cancel)?;
                Ok((
                    format!("OK scrolled down {value}"),
                    format!("scroll-down {value} steps"),
                ))
            }
            ActionSpec::Type {
                value, delay_ms, ..
            } => {
                let stats = self
                    .input
                    .type_text(value, *delay_ms, effective_mode, cancel)?;
                let verbose = match effective_mode {
                    ExecutionMode::Instant => format!(
                        "type {} chars (mode=instant, char_delay={}ms)",
                        stats.chars,
                        delay_ms.unwrap_or(0)
                    ),
                    ExecutionMode::Human => {
                        let base = delay_ms.unwrap_or(DEFAULT_HUMAN_CHAR_DELAY_MS);
                        format!(
                            "type {} chars (mode=human, char_delay=~{base}ms, typos={})",
                            stats.chars, stats.typos
                        )
                    }
                };
                Ok((format!("OK typed {} chars", stats.chars), verbose))
            }
            ActionSpec::Key { value } => {
                let combo = parse_key_combo(value)?;
                self.input.key_combo(&combo, cancel)?;
                Ok((format!("OK key {value}"), format!("key {value}")))
            }
            ActionSpec::Wait { value } => {
                if *value > MAX_WAIT_MS {
                    return Err(format!("Wait duration must be <= {MAX_WAIT_MS} ms"));
                }
                sleep_cancellable(Duration::from_millis(*value), cancel)?;
                Ok((format!("OK waited {value}ms"), format!("wait {value}ms")))
            }
            ActionSpec::Screenshot {
                output,
                app,
                monitor,
                crop,
                max_size,
            } => {
                enum ResolvedCaptureTarget {
                    App(String),
                    Monitor(u32),
                }
                let capture_target = if let Some(app_id) = app.as_deref() {
                    ResolvedCaptureTarget::App(normalize_app_id(app_id)?)
                } else if let Some(mon_id) = *monitor {
                    ResolvedCaptureTarget::Monitor(mon_id)
                } else {
                    match base_target {
                        Target::App(app_id) => {
                            ResolvedCaptureTarget::App(normalize_app_id(app_id)?)
                        }
                        Target::Monitor(mon_id) => ResolvedCaptureTarget::Monitor(*mon_id),
                        Target::DefaultPrimary | Target::Abs => ResolvedCaptureTarget::Monitor(1),
                    }
                };

                // Validate target & platform support before creating any managed directory on disk.
                match &capture_target {
                    ResolvedCaptureTarget::App(app_id) => {
                        self.backend.resolve_app(app_id)?;
                    }
                    ResolvedCaptureTarget::Monitor(mon_id) => {
                        self.backend.resolve_monitor(*mon_id)?;
                    }
                }

                let (path_buf, managed_cfg) = if let Some(explicit) = output {
                    (std::path::PathBuf::from(explicit), None)
                } else {
                    let cfg = crate::screenshots::load_effective_config()?;
                    let slug = match &capture_target {
                        ResolvedCaptureTarget::App(id) => format!("app-{id}"),
                        ResolvedCaptureTarget::Monitor(id) => format!("mon-{id}"),
                    };
                    let allocated = crate::screenshots::allocate_managed_path(&cfg.dir, &slug)?;
                    (allocated, Some(cfg))
                };

                let result = match &capture_target {
                    ResolvedCaptureTarget::App(app_id) => self
                        .backend
                        .screenshot_app(app_id, &path_buf, *crop, *max_size, cancel)?,
                    ResolvedCaptureTarget::Monitor(mon_id) => self
                        .backend
                        .screenshot_monitor(*mon_id, &path_buf, *crop, *max_size, cancel)?,
                };

                let pruned_suffix = if let Some(cfg) = managed_cfg
                    && path_buf.exists()
                {
                    let (removed, warnings) = crate::screenshots::auto_prune_best_effort(
                        &cfg.dir, cfg.policy, &path_buf, cancel,
                    );
                    for warning in warnings {
                        eprintln!("WARN: {warning}");
                    }
                    if removed > 0 {
                        format!(" pruned={removed}")
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };

                Ok((
                    format!("OK {} {}x{}", result.output, result.width, result.height),
                    format!(
                        "screenshot {} {}x{} ({}){pruned_suffix}",
                        result.output, result.width, result.height, result.target
                    ),
                ))
            }
        }
    }

    pub(crate) fn run_automation(
        &mut self,
        file: &AutomationFile,
        cli_target: &Target,
        cli_delay_ms: Option<u64>,
        cli_mode: Option<ExecutionMode>,
        cancel: &CancelFlag,
    ) -> Result<RunSummary, RunError> {
        let total: usize = file.automations.iter().map(|b| b.actions.len()).sum();
        let started = Instant::now();
        let mut steps = Vec::with_capacity(total);
        let mut global_step = 0usize;
        let file_mode = file.mode.or(cli_mode).unwrap_or_default();

        for block in &file.automations {
            let block_target =
                Target::from_optional(block.monitor, block.app.as_deref(), block.abs)
                    .unwrap_or_else(|| cli_target.clone());
            let block_mode = block.mode.unwrap_or(file_mode);
            let delay_ms = block
                .delay_ms
                .or(file.delay_ms)
                .or(cli_delay_ms)
                .unwrap_or(DEFAULT_BATCH_DELAY_MS);
            let delay = Duration::from_millis(delay_ms);

            for action in &block.actions {
                global_step += 1;
                if cancel.is_cancelled() {
                    return Err(RunError {
                        message: format!(
                            "step {global_step}/{total} ({}): Operation cancelled",
                            action.name()
                        ),
                        cancelled: true,
                    });
                }
                match self.run_action(action, &block_target, block_mode, cancel) {
                    Ok(trace) => steps.push(trace),
                    Err(err) => {
                        return Err(RunError {
                            message: format!(
                                "step {global_step}/{total} ({}): {}",
                                action.name(),
                                err.message
                            ),
                            cancelled: err.cancelled,
                        });
                    }
                }
                if global_step < total
                    && delay_ms > 0
                    && let Err(msg) = sleep_cancellable(delay, cancel)
                {
                    return Err(RunError {
                        message: format!(
                            "after step {global_step}/{total} ({}): {msg}",
                            action.name()
                        ),
                        cancelled: cancel.is_cancelled(),
                    });
                }
            }
        }

        Ok(RunSummary {
            completed: steps.len(),
            total,
            elapsed_ms: started.elapsed().as_millis() as u64,
            steps,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::{
        motion::Rect,
        schema::parse_and_validate,
        test_support::{Event, FakeMouse},
    };

    struct FakeBackend {
        monitors: HashMap<u32, ResolvedRect>,
        apps: HashMap<String, ResolvedRect>,
        focused: std::sync::Mutex<Vec<String>>,
        /// Scripted `window_state` answers; the last one repeats.
        states: std::sync::Mutex<std::collections::VecDeque<WindowState>>,
        window_ops: std::sync::Mutex<Vec<(WindowOp, Option<[u32; 2]>)>>,
        /// Number of upcoming `focus_app` calls that fail with a denial.
        focus_denials: std::sync::Mutex<u32>,
        /// Successful `focus_app` calls allowed before every later one is denied.
        focus_budget: std::sync::Mutex<Option<usize>>,
        /// Number of upcoming `is_foreground` answers that are `false`.
        foreground_misses: std::sync::Mutex<u32>,
    }

    impl FakeBackend {
        fn new() -> Self {
            let mut monitors = HashMap::new();
            monitors.insert(
                1,
                ResolvedRect {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                    label: "monitor:1".into(),
                },
            );
            monitors.insert(
                2,
                ResolvedRect {
                    x: -1080,
                    y: 0,
                    width: 1080,
                    height: 1920,
                    label: "monitor:2".into(),
                },
            );
            let mut apps = HashMap::new();
            apps.insert(
                "1a04f2".into(),
                ResolvedRect {
                    x: -980,
                    y: 200,
                    width: 800,
                    height: 600,
                    label: "app:1a04f2".into(),
                },
            );
            Self {
                monitors,
                apps,
                focused: std::sync::Mutex::new(Vec::new()),
                states: std::sync::Mutex::new([WindowState::Normal].into()),
                window_ops: std::sync::Mutex::new(Vec::new()),
                focus_denials: std::sync::Mutex::new(0),
                focus_budget: std::sync::Mutex::new(None),
                foreground_misses: std::sync::Mutex::new(0),
            }
        }

        fn script(&self, states: &[WindowState]) {
            *self.states.lock().unwrap() = states.iter().copied().collect();
        }
    }

    impl PlatformBackend for FakeBackend {
        fn resolve_monitor(&self, id: u32) -> Result<ResolvedRect, String> {
            self.monitors
                .get(&id)
                .cloned()
                .ok_or_else(|| format!("Monitor {id} not found"))
        }

        fn resolve_app(&self, id: &str) -> Result<ResolvedRect, String> {
            self.apps
                .get(id)
                .cloned()
                .ok_or_else(|| format!("Window {id} not found"))
        }

        fn focus_app(&self, id: &str, _cancel: &CancelFlag) -> Result<String, String> {
            let norm = normalize_app_id(id)?;
            if !self.apps.contains_key(&norm) {
                return Err(format!("Window {norm} not found"));
            }
            let mut denials = self.focus_denials.lock().unwrap();
            if *denials > 0 {
                *denials -= 1;
                return Err(FOCUS_DENIED.into());
            }
            let mut focused = self.focused.lock().unwrap();
            if self
                .focus_budget
                .lock()
                .unwrap()
                .is_some_and(|budget| focused.len() >= budget)
            {
                return Err(FOCUS_DENIED.into());
            }
            focused.push(norm.clone());
            Ok(norm)
        }

        fn window_state(&self, id: &str) -> Result<WindowState, String> {
            if !self.apps.contains_key(id) {
                return Err(format!("Window {id} not found"));
            }
            let mut states = self.states.lock().unwrap();
            Ok(if states.len() > 1 {
                states.pop_front().unwrap()
            } else {
                *states.front().unwrap()
            })
        }

        fn is_foreground(&self, id: &str) -> Result<bool, String> {
            let mut misses = self.foreground_misses.lock().unwrap();
            if *misses > 0 {
                *misses -= 1;
                return Ok(false);
            }
            Ok(self.apps.contains_key(id))
        }

        fn window_op(
            &self,
            id: &str,
            op: WindowOp,
            size: Option<[u32; 2]>,
            _cancel: &CancelFlag,
        ) -> Result<WindowState, String> {
            self.window_state(id)?;
            self.window_ops.lock().unwrap().push((op, size));
            let result = match op {
                WindowOp::Minimize => WindowState::Minimized,
                WindowOp::Maximize => WindowState::Maximized,
                _ => WindowState::Normal,
            };
            self.script(&[result]);
            Ok(result)
        }

        fn screenshot_app(
            &self,
            id: &str,
            output: &Path,
            _crop: Option<CropSpec>,
            _max_size: Option<u32>,
            _cancel: &CancelFlag,
        ) -> Result<ScreenshotResult, String> {
            let rect = self.resolve_app(id)?;
            Ok(ScreenshotResult {
                output: output.display().to_string(),
                target: rect.label,
                width: rect.width,
                height: rect.height,
                scale_x: 1.0,
                scale_y: 1.0,
            })
        }

        fn screenshot_monitor(
            &self,
            id: u32,
            output: &Path,
            _crop: Option<CropSpec>,
            _max_size: Option<u32>,
            _cancel: &CancelFlag,
        ) -> Result<ScreenshotResult, String> {
            let rect = self.resolve_monitor(id)?;
            Ok(ScreenshotResult {
                output: output.display().to_string(),
                target: rect.label,
                width: rect.width,
                height: rect.height,
                scale_x: 1.0,
                scale_y: 1.0,
            })
        }
    }

    fn setup() -> (
        Runner<FakeMouse, FakeBackend>,
        std::sync::Arc<std::sync::Mutex<crate::test_support::FakeState>>,
    ) {
        let (mouse, state) = FakeMouse::new();
        {
            let mut s = state.lock().unwrap();
            s.desktop = Some(Rect {
                x: -1080,
                y: 0,
                width: 3640,
                height: 1920,
            });
            s.position = (100, 100);
        }
        (
            Runner::new(InputEngine::new(mouse), FakeBackend::new()),
            state,
        )
    }

    #[test]
    fn translates_monitor_and_app_relative_coordinates_to_virtual_desktop() {
        let (mut runner, state) = setup();
        let cancel = CancelFlag::new();

        // Monitor 2 origin is (-1080, 0), so (100, 50) -> (-980, 50).
        let move_mon2 = ActionSpec::Move {
            value: [100, 50],
            duration_ms: Some(100),
            mode: None,
            monitor: None,
            app: None,
            abs: None,
        };
        runner
            .run_action(
                &move_mon2,
                &Target::Monitor(2),
                ExecutionMode::Human,
                &cancel,
            )
            .unwrap();
        assert_eq!(state.lock().unwrap().position, (-980, 50));

        // App 1a04f2 origin is (-980, 200), so (10, 20) -> (-970, 220).
        let move_app = ActionSpec::Move {
            value: [10, 20],
            duration_ms: Some(100),
            mode: None,
            monitor: None,
            app: None,
            abs: None,
        };
        runner
            .run_action(
                &move_app,
                &Target::App("1a04f2".into()),
                ExecutionMode::Human,
                &cancel,
            )
            .unwrap();
        assert_eq!(state.lock().unwrap().position, (-970, 220));

        // Out-of-bounds relative to app (width 800) fails without moving.
        let bad = ActionSpec::Move {
            value: [800, 20],
            duration_ms: Some(100),
            mode: None,
            monitor: None,
            app: None,
            abs: None,
        };
        let err = runner
            .run_action(
                &bad,
                &Target::App("1a04f2".into()),
                ExecutionMode::Human,
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("outside app:1a04f2"));
        assert_eq!(state.lock().unwrap().position, (-970, 220));
    }

    fn window_action(
        runner: &mut Runner<FakeMouse, FakeBackend>,
        op: WindowOp,
        size: Option<[u32; 2]>,
        slot: Option<SnapSlot>,
    ) -> Result<StepTrace, RunError> {
        let action = ActionSpec::Window {
            value: "1a04f2".into(),
            op,
            size,
            slot,
        };
        runner.run_action(
            &action,
            &Target::DefaultPrimary,
            ExecutionMode::Instant,
            &CancelFlag::new(),
        )
    }

    fn win_arrow_presses(
        state: &std::sync::Arc<std::sync::Mutex<crate::test_support::FakeState>>,
    ) -> usize {
        state
            .lock()
            .unwrap()
            .events
            .iter()
            .filter(|e| matches!(e, Event::Key(enigo::Key::Meta, enigo::Direction::Press)))
            .count()
    }

    #[test]
    fn snap_walks_the_verified_path_focusing_before_each_key() {
        let (mut runner, state) = setup();
        // initial, after win+right, after win+up, final read
        runner.backend.script(&[
            WindowState::Normal,
            WindowState::Right,
            WindowState::TopRight,
        ]);
        let trace =
            window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::TopRight)).unwrap();
        assert_eq!(trace.compact, "OK window 1a04f2 top-right");
        assert_eq!(win_arrow_presses(&state), 2);
        // one focus before each key plus one after docking
        assert_eq!(runner.backend.focused.lock().unwrap().len(), 3);
    }

    #[test]
    fn snap_to_the_current_slot_sends_nothing_and_unsnap_of_normal_is_a_noop() {
        let (mut runner, state) = setup();
        runner.backend.script(&[WindowState::Left]);
        window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
        runner.backend.script(&[WindowState::Normal]);
        let trace = window_action(&mut runner, WindowOp::Unsnap, None, None).unwrap();
        assert_eq!(trace.compact, "OK window 1a04f2 normal");
        assert_eq!(win_arrow_presses(&state), 0);
        assert!(runner.backend.focused.lock().unwrap().is_empty());
    }

    #[test]
    fn unsnap_uses_the_opposite_arrow_and_restores_minimized_windows_first() {
        let (mut runner, state) = setup();
        // minimized -> (restore op returns Normal) -> goal Normal needs no keys
        runner.backend.script(&[WindowState::Minimized]);
        window_action(&mut runner, WindowOp::Unsnap, None, None).unwrap();
        assert_eq!(
            runner.backend.window_ops.lock().unwrap().as_slice(),
            &[(WindowOp::Restore, None)]
        );
        assert_eq!(win_arrow_presses(&state), 0);

        runner
            .backend
            .script(&[WindowState::Left, WindowState::Normal]);
        window_action(&mut runner, WindowOp::Unsnap, None, None).unwrap();
        assert_eq!(win_arrow_presses(&state), 1);
    }

    #[test]
    fn denied_focus_is_retried_up_to_five_attempts_but_the_key_is_sent_once() {
        let (mut runner, state) = setup();
        runner
            .backend
            .script(&[WindowState::Normal, WindowState::Left]);
        *runner.backend.focus_denials.lock().unwrap() = 4;
        let trace = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
        assert_eq!(trace.compact, "OK window 1a04f2 left");
        assert_eq!(win_arrow_presses(&state), 1);

        let (mut runner, state) = setup();
        runner.backend.script(&[WindowState::Normal]);
        *runner.backend.focus_denials.lock().unwrap() = 9;
        let err =
            window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap_err();
        assert!(err.message.contains("after 5 attempts"), "{}", err.message);
        assert_eq!(win_arrow_presses(&state), 0);
        assert_eq!(*runner.backend.focus_denials.lock().unwrap(), 4);
    }

    #[test]
    fn focus_that_is_lost_right_after_it_succeeds_is_retried_before_the_key() {
        let (mut runner, state) = setup();
        runner
            .backend
            .script(&[WindowState::Normal, WindowState::Left]);
        *runner.backend.foreground_misses.lock().unwrap() = 2;
        window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
        assert_eq!(win_arrow_presses(&state), 1);
        // 3 focus attempts for the key + the final best-effort refocus
        assert_eq!(runner.backend.focused.lock().unwrap().len(), 4);
    }

    #[test]
    fn snap_reports_when_the_foreground_could_not_be_restored() {
        let (mut runner, _state) = setup();
        runner
            .backend
            .script(&[WindowState::Normal, WindowState::Left]);
        *runner.backend.focus_budget.lock().unwrap() = Some(1);
        let trace = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
        assert_eq!(
            trace.compact,
            "OK window 1a04f2 left (not foreground; run focus before further input)"
        );
    }

    #[test]
    fn snap_fails_when_the_final_state_is_not_the_goal() {
        let (mut runner, state) = setup();
        // the key's result is verified, then the window drifts back before the final read
        runner
            .backend
            .script(&[WindowState::Normal, WindowState::Left, WindowState::Normal]);
        let err =
            window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap_err();
        assert!(
            err.message.contains("ended normal, expected left"),
            "{}",
            err.message
        );
        assert_eq!(win_arrow_presses(&state), 1);
    }

    #[test]
    fn cancellation_during_snap_sends_no_key() {
        let (mut runner, state) = setup();
        runner.backend.script(&[WindowState::Normal]);
        let cancel = CancelFlag::new();
        cancel.cancel();
        let action = ActionSpec::Window {
            value: "1a04f2".into(),
            op: WindowOp::Snap,
            size: None,
            slot: Some(SnapSlot::Left),
        };
        let err = runner
            .run_action(
                &action,
                &Target::DefaultPrimary,
                ExecutionMode::Instant,
                &cancel,
            )
            .unwrap_err();
        assert!(err.cancelled, "{}", err.message);
        assert_eq!(win_arrow_presses(&state), 0);
    }

    #[test]
    fn a_missing_window_is_not_retried() {
        let (mut runner, state) = setup();
        let action = ActionSpec::Window {
            value: "ffff".into(),
            op: WindowOp::Snap,
            size: None,
            slot: Some(SnapSlot::Left),
        };
        let err = runner
            .run_action(
                &action,
                &Target::DefaultPrimary,
                ExecutionMode::Instant,
                &CancelFlag::new(),
            )
            .unwrap_err();
        assert!(err.message.contains("not found"));
        assert_eq!(win_arrow_presses(&state), 0);
    }

    #[test]
    fn snap_stops_after_a_failed_step_without_retrying() {
        let (mut runner, state) = setup();
        // start Normal, then the backend fails while verifying the first key's result.
        runner.backend.script(&[WindowState::Normal]);
        let err =
            window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap_err();
        assert!(err.message.contains("expected left"), "{}", err.message);
        assert_eq!(win_arrow_presses(&state), 1);
    }

    #[test]
    fn api_window_ops_pass_through_the_backend() {
        let (mut runner, _state) = setup();
        let trace = window_action(&mut runner, WindowOp::Resize, Some([800, 600]), None).unwrap();
        assert_eq!(trace.compact, "OK window 1a04f2 normal");
        let trace = window_action(&mut runner, WindowOp::Minimize, None, None).unwrap();
        assert_eq!(trace.compact, "OK window 1a04f2 minimized");
        assert_eq!(
            runner.backend.window_ops.lock().unwrap().as_slice(),
            &[
                (WindowOp::Resize, Some([800, 600])),
                (WindowOp::Minimize, None)
            ]
        );
    }

    #[test]
    fn batch_run_executes_multi_block_and_fails_fast_on_error() {
        let (mut runner, state) = setup();
        let json = r#"{
            "delay_ms": 0,
            "mode": "instant",
            "automations": [
                {
                    "app": "1a04f2",
                    "actions": [
                        { "type": "focus", "value": "1a04f2" },
                        { "type": "move-click", "value": [50, 60], "duration_ms": 100 },
                        { "type": "type", "value": "hi" }
                    ]
                },
                {
                    "monitor": 2,
                    "actions": [
                        { "type": "click", "value": [9999, 10] },
                        { "type": "type", "value": "never-sent" }
                    ]
                }
            ]
        }"#;
        let file = parse_and_validate(json).unwrap();
        let err = runner
            .run_automation(
                &file,
                &Target::DefaultPrimary,
                Some(0),
                None,
                &CancelFlag::new(),
            )
            .unwrap_err();
        assert!(err.message.starts_with("step 4/5 (click):"));
        assert!(!err.cancelled);
        let events = &state.lock().unwrap().events;
        assert!(events.contains(&Event::Text("h".into())));
        assert!(events.contains(&Event::Text("i".into())));
        assert!(!events.contains(&Event::Text("n".into())));
    }

    #[test]
    fn mode_precedence_and_instant_mode_preserves_inter_action_delay() {
        let (mut runner, state) = setup();
        let json = r#"{
            "delay_ms": 40,
            "mode": "instant",
            "automations": [
                {
                    "monitor": 1,
                    "actions": [
                        { "type": "move", "value": [300, 300] },
                        { "type": "type", "value": "fast" }
                    ]
                },
                {
                    "monitor": 1,
                    "mode": "human",
                    "actions": [
                        { "type": "move", "value": [500, 500], "duration_ms": 100 },
                        { "type": "move", "value": [600, 600], "mode": "instant" }
                    ]
                }
            ]
        }"#;
        let file = parse_and_validate(json).unwrap();
        let summary = runner
            .run_automation(
                &file,
                &Target::DefaultPrimary,
                None,
                Some(ExecutionMode::Human),
                &CancelFlag::new(),
            )
            .unwrap();
        assert_eq!(summary.completed, 4);
        assert!(summary.steps[0].verbose.contains("mode=instant"));
        assert!(summary.steps[1].verbose.contains("mode=instant"));
        assert!(summary.steps[2].verbose.contains("mode=human"));
        assert!(summary.steps[3].verbose.contains("mode=instant"));
        // 3 inter-action gaps of 40ms + 100ms human move => well over 180ms.
        assert!(
            summary.elapsed_ms >= 180,
            "expected inter-action delays to be preserved, got {}ms",
            summary.elapsed_ms
        );

        let events = state.lock().unwrap().events.clone();
        // Step 1 (instant move to 300,300) is the very first event.
        assert_eq!(events[0], Event::Move(300, 300));
        // Step 2 (instant type "fast") immediately follows with no typos/backspaces.
        assert_eq!(
            &events[1..5],
            &[
                Event::Text("f".into()),
                Event::Text("a".into()),
                Event::Text("s".into()),
                Event::Text("t".into()),
            ]
        );
        // Step 3 (human move to 500,500) produces multiple intermediate Move events,
        // and Step 4 (action-level instant override to 600,600) is a single trailing Move.
        let moves_after_type: Vec<(i32, i32)> = events[5..]
            .iter()
            .map(|e| match *e {
                Event::Move(x, y) => (x, y),
                ref other => panic!("expected Move, got {other:?}"),
            })
            .collect();
        assert!(moves_after_type.len() > 3);
        assert_eq!(moves_after_type[moves_after_type.len() - 2], (500, 500));
        assert_eq!(moves_after_type[moves_after_type.len() - 1], (600, 600));
    }

    #[test]
    fn screenshot_action_normalizes_hex_app_id_and_validates_target_before_capture() {
        let (mut runner, _) = setup();
        let cancel = CancelFlag::new();

        // Explicit output with uppercase 0x-prefixed app ID normalizes to app:1a04f2.
        let action = ActionSpec::Screenshot {
            output: Some("explicit.png".into()),
            app: Some("0x1A04F2".into()),
            monitor: None,
            crop: None,
            max_size: None,
        };
        let trace = runner
            .run_action(
                &action,
                &Target::DefaultPrimary,
                ExecutionMode::Human,
                &cancel,
            )
            .unwrap();
        assert_eq!(trace.compact, "OK explicit.png 800x600");
        assert!(trace.verbose.contains("(app:1a04f2)"));

        // Non-existent target fails fast even when output is omitted.
        let missing = ActionSpec::Screenshot {
            output: None,
            app: Some("deadbeef".into()),
            monitor: None,
            crop: None,
            max_size: None,
        };
        let err = runner
            .run_action(
                &missing,
                &Target::DefaultPrimary,
                ExecutionMode::Human,
                &cancel,
            )
            .unwrap_err();
        assert!(err.message.contains("Window deadbeef not found"));
    }
}
