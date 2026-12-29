use std::time::{Duration, Instant};

use enigo::{Axis, Button};
use serde::Serialize;

use crate::{
    backend::PlatformBackend,
    cancel::{CancelFlag, sleep_cancellable},
    input::{Desktop, InputEngine, parse_key_combo},
    output::{screenshot_line, text_block, ui_table},
    schema::{
        ActionSpec, AutomationFile, DEFAULT_TEXT_LINES, ExecutionMode, MAX_DELAY_MS, MAX_WAIT_MS,
        MouseButton, normalize_app_id,
    },
    screenshots::{app_slug, monitor_slug, prepare_output, prune_after_capture},
    typing::DEFAULT_HUMAN_CHAR_DELAY_MS,
    ui,
    view::CoordMap,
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

/// Suffix of a `window` step whose target could not get the foreground back.
pub(crate) const NOT_FOREGROUND: &str = " (not foreground; run focus before further input)";

const MAP_WITH_ABS: &str = "A map cannot be used with raw (abs) coordinates";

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
    pub map: Option<CoordMap>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StepTrace {
    pub action: String,
    pub compact: String,
    #[serde(skip)]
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
    /// Steps a failed batch completed before the error (`None` outside `run_automation`).
    pub partial: Option<RunSummary>,
}

enum ResolvedCaptureTarget {
    App(String),
    Monitor(u32),
}

impl ResolvedCaptureTarget {
    fn slug(&self) -> String {
        match self {
            Self::App(id) => app_slug(id),
            Self::Monitor(id) => monitor_slug(id),
        }
    }
}

/// Coordinate space of the target's default screenshot. The non-Windows primary display has no
/// screenshots, so its coordinates stay physical.
fn default_map(target: &Target, rect: &ResolvedRect) -> CoordMap {
    let mut map = CoordMap::view(rect.width, rect.height);
    if cfg!(not(windows)) && *target == Target::DefaultPrimary {
        map.img = map.src;
    }
    map
}

fn check_fit(map: &CoordMap, rect: &ResolvedRect) -> Result<(), String> {
    if map.fits(rect.width, rect.height) {
        return Ok(());
    }
    Err(format!(
        "Map {map} does not fit {} ({}x{} px); take a new screenshot",
        rect.label, rect.width, rect.height
    ))
}

/// Cancellable pause shared by `kmm wait` and the `wait` action; needs no input backend.
pub(crate) fn wait_step(ms: u64, cancel: &CancelFlag) -> Result<(String, String), String> {
    if ms > MAX_WAIT_MS {
        return Err(format!("Wait duration must be <= {MAX_WAIT_MS} ms"));
    }
    sleep_cancellable(Duration::from_millis(ms), cancel)?;
    Ok((format!("OK waited {ms}ms"), format!("wait {ms}ms")))
}

pub(crate) struct Runner<M: Desktop, B: PlatformBackend> {
    input: InputEngine<M>,
    backend: B,
    /// Map of a non-default screenshot (`--map`) that point coordinates refer to.
    pub map: Option<CoordMap>,
}

impl<M: Desktop, B: PlatformBackend> Runner<M, B> {
    pub(crate) fn new(input: InputEngine<M>, backend: B) -> Self {
        Self {
            input,
            backend,
            map: None,
        }
    }

    pub(crate) fn cursor_in_target(
        &self,
        target: &Target,
    ) -> Result<(i32, i32, i32, i32, String), String> {
        let pos = self.input.position()?;
        let Some(rect) = self.resolve_rect(target)? else {
            return Ok((pos.x, pos.y, pos.x, pos.y, "abs".into()));
        };
        let (x, y) = default_map(target, &rect).to_image(
            i64::from(pos.x) - i64::from(rect.x),
            i64::from(pos.y) - i64::from(rect.y),
        );
        let narrow = |v| i32::try_from(v).map_err(|_| "Cursor coordinate overflow");
        Ok((narrow(x)?, narrow(y)?, pos.x, pos.y, rect.label))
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
            if self.map.is_some() {
                return Err(MAP_WITH_ABS.into());
            }
            return Ok((x, y, "abs".into()));
        };
        let map = self.map.unwrap_or_else(|| default_map(target, &rect));
        check_fit(&map, &rect)?;
        let Some((tx, ty)) = map.to_target(x, y) else {
            return Err(format!(
                "Coordinates ({x},{y}) are outside {} ({}x{} in screenshot pixels)",
                rect.label, map.img.0, map.img.1
            ));
        };
        let narrow = |v| i32::try_from(v).map_err(|_| "Resolved coordinate overflow");
        Ok((
            narrow(i64::from(rect.x) + tx)?,
            narrow(i64::from(rect.y) + ty)?,
            rect.label,
        ))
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
                partial: None,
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
                let note = if foreground { "" } else { NOT_FOREGROUND };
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
            ActionSpec::Wait { value } => wait_step(*value, cancel),
            ActionSpec::Screenshot {
                output,
                app,
                monitor,
                crop,
                max_size,
                full,
            } => {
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

                let (path_buf, managed_cfg) = prepare_output(
                    output.as_ref().map(std::path::PathBuf::from),
                    &capture_target.slug(),
                )?;

                let result = match &capture_target {
                    ResolvedCaptureTarget::App(app_id) => self
                        .backend
                        .screenshot_app(app_id, &path_buf, *crop, *max_size, *full, cancel)?,
                    ResolvedCaptureTarget::Monitor(mon_id) => self
                        .backend
                        .screenshot_monitor(*mon_id, &path_buf, *crop, *max_size, *full, cancel)?,
                };

                let pruned_suffix =
                    match prune_after_capture(managed_cfg.as_ref(), &path_buf, cancel) {
                        Some(removed) if removed > 0 => format!(" pruned={removed}"),
                        _ => String::new(),
                    };

                let line = screenshot_line(
                    &result.output,
                    result.width,
                    result.height,
                    &result.target,
                    result.map,
                );
                Ok((
                    format!("OK {line}"),
                    format!("screenshot {line} ({}){pruned_suffix}", result.target),
                ))
            }
            ActionSpec::Ui { value, find, all } => {
                let id = normalize_app_id(value)?;
                let listing = ui::read(&self.backend, &id, find.as_deref(), *all, cancel)?;
                let table = ui_table(&listing);
                let verbose = format!("ui app:{id}\n{table}\n{} listed", listing.items.len());
                Ok((table, verbose))
            }
            ActionSpec::Text { value, lines } => {
                let id = normalize_app_id(value)?;
                let lines = lines.unwrap_or(DEFAULT_TEXT_LINES);
                let panes = ui::read_text(&self.backend, &id, lines, cancel)?;
                let text = text_block(&panes);
                let verbose = format!("text app:{id} (panes={})\n{text}", panes.len());
                Ok((text, verbose))
            }
        }
    }

    /// Rejects block maps that can never work before any input is sent. Window sizes are checked
    /// only at each point, because earlier steps may resize the window.
    fn check_block_maps(&self, file: &AutomationFile, cli_target: &Target) -> Result<(), String> {
        for (idx, block) in file.automations.iter().enumerate() {
            let Some(map) = &block.map else { continue };
            let target = Target::from_optional(block.monitor, block.app.as_deref(), block.abs)
                .unwrap_or_else(|| cli_target.clone());
            let checked = match &target {
                Target::App(_) => Ok(()),
                _ => match self.resolve_rect(&target) {
                    Ok(Some(rect)) => check_fit(map, &rect),
                    Ok(None) => Err(MAP_WITH_ABS.into()),
                    Err(err) => Err(err),
                },
            };
            checked.map_err(|err| format!("automation[{}]: {err}", idx + 1))?;
        }
        Ok(())
    }

    pub(crate) fn run_automation(
        &mut self,
        file: &AutomationFile,
        cli_target: &Target,
        cli_delay_ms: Option<u64>,
        cli_mode: Option<ExecutionMode>,
        cancel: &CancelFlag,
    ) -> Result<RunSummary, RunError> {
        self.check_block_maps(file, cli_target)
            .map_err(|message| RunError {
                message,
                cancelled: cancel.is_cancelled(),
                partial: None,
            })?;
        let total: usize = file.automations.iter().map(|b| b.actions.len()).sum();
        let started = Instant::now();
        let summarize = |steps: Vec<StepTrace>| RunSummary {
            completed: steps.len(),
            total,
            elapsed_ms: started.elapsed().as_millis() as u64,
            steps,
        };
        let mut steps = Vec::with_capacity(total);
        let mut global_step = 0usize;
        let file_mode = file.mode.or(cli_mode).unwrap_or_default();

        for block in &file.automations {
            let block_target =
                Target::from_optional(block.monitor, block.app.as_deref(), block.abs)
                    .unwrap_or_else(|| cli_target.clone());
            self.map = block.map;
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
                        partial: Some(summarize(steps)),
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
                            partial: Some(summarize(steps)),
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
                        partial: Some(summarize(steps)),
                    });
                }
            }
        }

        Ok(summarize(steps))
    }
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
