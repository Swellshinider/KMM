use enigo::Button;
use serde::{Deserialize, Serialize};

use crate::{
    input::{MAX_CHAR_DELAY_MS, MAX_HOLD_MS, MAX_SCROLL_STEPS, MAX_TYPE_CHARS, parse_key_combo},
    view::CoordMap,
    window_ops::{SnapSlot, WindowOp},
};

pub(crate) const MAX_DELAY_MS: u64 = 60_000;
pub(crate) const MAX_WAIT_MS: u64 = 60_000;
pub(crate) const MIN_MOVE_DURATION_MS: u64 = 100;
pub(crate) const MAX_MOVE_DURATION_MS: u64 = 5_000;
pub(crate) const MAX_WINDOW_EDGE_PX: u32 = 32_767;
pub(crate) const DEFAULT_TEXT_LINES: u32 = 50;
pub(crate) const MAX_TEXT_LINES: u32 = 1_000;

/// Normalizes and validates a hexadecimal window handle (e.g. `1a04f2` or `0x1A04F2` -> `1a04f2`).
pub(crate) fn normalize_app_id(raw: &str) -> Result<String, String> {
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
    Ok(format!("{value:x}"))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ExecutionMode {
    Human,
    #[default]
    Instant,
}

impl ExecutionMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Instant => "instant",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl From<MouseButton> for Button {
    fn from(value: MouseButton) -> Self {
        match value {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CropSpec {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[cfg(windows)]
impl From<CropSpec> for crate::capture::Region {
    fn from(c: CropSpec) -> Self {
        Self {
            x: c.x,
            y: c.y,
            width: c.width,
            height: c.height,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AutomationFile {
    pub delay_ms: Option<u64>,
    pub mode: Option<ExecutionMode>,
    pub automations: Vec<AutomationBlock>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AutomationBlock {
    pub monitor: Option<u32>,
    pub app: Option<String>,
    pub abs: Option<bool>,
    pub map: Option<CoordMap>,
    pub delay_ms: Option<u64>,
    pub mode: Option<ExecutionMode>,
    pub actions: Vec<ActionSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum ActionSpec {
    Focus {
        value: String,
    },
    Window {
        value: String,
        op: WindowOp,
        size: Option<[u32; 2]>,
        slot: Option<SnapSlot>,
    },
    Move {
        value: [i32; 2],
        duration_ms: Option<u64>,
        mode: Option<ExecutionMode>,
        monitor: Option<u32>,
        app: Option<String>,
        abs: Option<bool>,
    },
    Click {
        value: Option<[i32; 2]>,
        button: Option<MouseButton>,
        mode: Option<ExecutionMode>,
        monitor: Option<u32>,
        app: Option<String>,
        abs: Option<bool>,
    },
    DoubleClick {
        value: Option<[i32; 2]>,
        button: Option<MouseButton>,
        mode: Option<ExecutionMode>,
        monitor: Option<u32>,
        app: Option<String>,
        abs: Option<bool>,
    },
    MoveClick {
        value: [i32; 2],
        button: Option<MouseButton>,
        duration_ms: Option<u64>,
        delay_ms: Option<u64>,
        mode: Option<ExecutionMode>,
        monitor: Option<u32>,
        app: Option<String>,
        abs: Option<bool>,
    },
    Hold {
        value: u64,
        at: Option<[i32; 2]>,
        button: Option<MouseButton>,
        mode: Option<ExecutionMode>,
        monitor: Option<u32>,
        app: Option<String>,
        abs: Option<bool>,
    },
    Drag {
        from: [i32; 2],
        to: [i32; 2],
        button: Option<MouseButton>,
        duration_ms: Option<u64>,
        mode: Option<ExecutionMode>,
        monitor: Option<u32>,
        app: Option<String>,
        abs: Option<bool>,
    },
    ScrollUp {
        value: u32,
    },
    ScrollDown {
        value: u32,
    },
    Type {
        value: String,
        delay_ms: Option<u64>,
        mode: Option<ExecutionMode>,
    },
    Key {
        value: String,
    },
    Wait {
        value: u64,
    },
    Screenshot {
        output: Option<String>,
        app: Option<String>,
        monitor: Option<u32>,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        #[serde(default)]
        full: bool,
    },
    Ui {
        value: String,
        find: Option<String>,
        #[serde(default)]
        all: bool,
    },
    Text {
        value: String,
        lines: Option<u32>,
    },
}

impl ActionSpec {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Focus { .. } => "focus",
            Self::Window { .. } => "window",
            Self::Move { .. } => "move",
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double-click",
            Self::MoveClick { .. } => "move-click",
            Self::Hold { .. } => "hold",
            Self::Drag { .. } => "drag",
            Self::ScrollUp { .. } => "scroll-up",
            Self::ScrollDown { .. } => "scroll-down",
            Self::Type { .. } => "type",
            Self::Key { .. } => "key",
            Self::Wait { .. } => "wait",
            Self::Screenshot { .. } => "screenshot",
            Self::Ui { .. } => "ui",
            Self::Text { .. } => "text",
        }
    }

    pub(crate) fn mode(&self) -> Option<ExecutionMode> {
        match self {
            Self::Move { mode, .. }
            | Self::Click { mode, .. }
            | Self::DoubleClick { mode, .. }
            | Self::MoveClick { mode, .. }
            | Self::Hold { mode, .. }
            | Self::Drag { mode, .. }
            | Self::Type { mode, .. } => *mode,
            Self::Focus { .. }
            | Self::Window { .. }
            | Self::ScrollUp { .. }
            | Self::ScrollDown { .. }
            | Self::Key { .. }
            | Self::Wait { .. }
            | Self::Screenshot { .. }
            | Self::Ui { .. }
            | Self::Text { .. } => None,
        }
    }

    /// Points given in the action's coordinate space.
    fn points(&self) -> Vec<[i32; 2]> {
        match self {
            Self::Move { value, .. } | Self::MoveClick { value, .. } => vec![*value],
            Self::Click { value, .. } | Self::DoubleClick { value, .. } => {
                value.iter().copied().collect()
            }
            Self::Hold { at, .. } => at.iter().copied().collect(),
            Self::Drag { from, to, .. } => vec![*from, *to],
            _ => vec![],
        }
    }

    fn overrides_target(&self) -> bool {
        match self {
            Self::Move {
                monitor, app, abs, ..
            }
            | Self::Click {
                monitor, app, abs, ..
            }
            | Self::DoubleClick {
                monitor, app, abs, ..
            }
            | Self::MoveClick {
                monitor, app, abs, ..
            }
            | Self::Hold {
                monitor, app, abs, ..
            }
            | Self::Drag {
                monitor, app, abs, ..
            } => monitor.is_some() || app.is_some() || *abs == Some(true),
            Self::Screenshot { monitor, app, .. } => monitor.is_some() || app.is_some(),
            _ => false,
        }
    }
}

pub(crate) fn parse_and_validate(raw: &str) -> Result<AutomationFile, String> {
    // Windows PowerShell 5.1 prepends a BOM to UTF-8 files and, on a UTF-8 console, to pipes.
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let file: AutomationFile =
        serde_json::from_str(raw).map_err(|error| format!("Invalid automation JSON: {error}"))?;
    validate_file(&file)?;
    Ok(file)
}

fn validate_target_fields(
    monitor: Option<u32>,
    app: Option<&str>,
    abs: Option<bool>,
    context: &str,
) -> Result<(), String> {
    let abs_on = abs.unwrap_or(false);
    let count = usize::from(monitor.is_some()) + usize::from(app.is_some()) + usize::from(abs_on);
    if count > 1 {
        return Err(format!(
            "{context}: specify at most one of 'monitor', 'app', or 'abs: true'"
        ));
    }
    if let Some(id) = monitor
        && id == 0
    {
        return Err(format!("{context}: monitor id must be >= 1"));
    }
    if let Some(app_id) = app {
        normalize_app_id(app_id).map_err(|e| format!("{context}: {e}"))?;
    }
    Ok(())
}

fn validate_duration(duration_ms: Option<u64>, context: &str) -> Result<(), String> {
    if let Some(ms) = duration_ms
        && !(MIN_MOVE_DURATION_MS..=MAX_MOVE_DURATION_MS).contains(&ms)
    {
        return Err(format!(
            "{context}: duration_ms must be between {MIN_MOVE_DURATION_MS} and {MAX_MOVE_DURATION_MS}"
        ));
    }
    Ok(())
}

pub(crate) fn validate_window_op(
    op: WindowOp,
    size: Option<[u32; 2]>,
    slot: Option<SnapSlot>,
    context: &str,
) -> Result<(), String> {
    let name = op.as_str();
    if (op == WindowOp::Resize) != size.is_some() {
        return Err(format!(
            "{context}: 'size' is required for resize and only valid there"
        ));
    }
    if (op == WindowOp::Snap) != slot.is_some() {
        return Err(format!(
            "{context}: 'slot' is required for snap and only valid there (op '{name}')"
        ));
    }
    if size.is_some_and(|edges| edges.iter().any(|e| !(1..=MAX_WINDOW_EDGE_PX).contains(e))) {
        return Err(format!(
            "{context}: size must be between 1x1 and {MAX_WINDOW_EDGE_PX}x{MAX_WINDOW_EDGE_PX}"
        ));
    }
    Ok(())
}

fn validate_delay(delay_ms: Option<u64>, context: &str) -> Result<(), String> {
    if let Some(ms) = delay_ms
        && ms > MAX_DELAY_MS
    {
        return Err(format!("{context}: delay_ms must be <= {MAX_DELAY_MS}"));
    }
    Ok(())
}

fn validate_file(file: &AutomationFile) -> Result<(), String> {
    validate_delay(file.delay_ms, "file")?;
    if file.automations.is_empty() {
        return Err("Automation file must contain at least one entry in 'automations'".into());
    }
    for (b_idx, block) in file.automations.iter().enumerate() {
        let b_ctx = format!("automation[{}]", b_idx + 1);
        validate_target_fields(block.monitor, block.app.as_deref(), block.abs, &b_ctx)?;
        validate_delay(block.delay_ms, &b_ctx)?;
        if block.map.is_some() && block.abs == Some(true) {
            return Err(format!("{b_ctx}: 'map' cannot be combined with 'abs'"));
        }
        if block.actions.is_empty() {
            return Err(format!("{b_ctx}: 'actions' must not be empty"));
        }
        for (a_idx, action) in block.actions.iter().enumerate() {
            let ctx = format!("{b_ctx}.action[{}] ({})", a_idx + 1, action.name());
            if block.map.is_some() && action.overrides_target() {
                return Err(format!(
                    "{ctx}: 'monitor', 'app', or 'abs' cannot be overridden in a block with 'map'"
                ));
            }
            if let Some(map) = block.map
                && let Some([x, y]) = action
                    .points()
                    .into_iter()
                    .find(|&[x, y]| map.to_target(x, y).is_none())
            {
                return Err(format!(
                    "{ctx}: ({x},{y}) is outside the {}x{} image of 'map'",
                    map.img.0, map.img.1
                ));
            }
            match action {
                ActionSpec::Focus { value } | ActionSpec::Ui { value, .. } => {
                    normalize_app_id(value).map_err(|e| format!("{ctx}: {e}"))?;
                }
                ActionSpec::Text { value, lines } => {
                    normalize_app_id(value).map_err(|e| format!("{ctx}: {e}"))?;
                    if lines.is_some_and(|n| !(1..=MAX_TEXT_LINES).contains(&n)) {
                        return Err(format!(
                            "{ctx}: lines must be between 1 and {MAX_TEXT_LINES}"
                        ));
                    }
                }
                ActionSpec::Window {
                    value,
                    op,
                    size,
                    slot,
                } => {
                    normalize_app_id(value).map_err(|e| format!("{ctx}: {e}"))?;
                    validate_window_op(*op, *size, *slot, &ctx)?;
                }
                ActionSpec::Move {
                    duration_ms,
                    monitor,
                    app,
                    abs,
                    ..
                } => {
                    validate_target_fields(*monitor, app.as_deref(), *abs, &ctx)?;
                    validate_duration(*duration_ms, &ctx)?;
                }
                ActionSpec::Click {
                    monitor, app, abs, ..
                }
                | ActionSpec::DoubleClick {
                    monitor, app, abs, ..
                } => {
                    validate_target_fields(*monitor, app.as_deref(), *abs, &ctx)?;
                }
                ActionSpec::MoveClick {
                    duration_ms,
                    delay_ms,
                    monitor,
                    app,
                    abs,
                    ..
                } => {
                    validate_target_fields(*monitor, app.as_deref(), *abs, &ctx)?;
                    validate_duration(*duration_ms, &ctx)?;
                    validate_delay(*delay_ms, &ctx)?;
                }
                ActionSpec::Hold {
                    value,
                    monitor,
                    app,
                    abs,
                    ..
                } => {
                    validate_target_fields(*monitor, app.as_deref(), *abs, &ctx)?;
                    if !(1..=MAX_HOLD_MS).contains(value) {
                        return Err(format!(
                            "{ctx}: hold duration must be between 1 and {MAX_HOLD_MS} ms"
                        ));
                    }
                }
                ActionSpec::Drag {
                    duration_ms,
                    monitor,
                    app,
                    abs,
                    ..
                } => {
                    validate_target_fields(*monitor, app.as_deref(), *abs, &ctx)?;
                    validate_duration(*duration_ms, &ctx)?;
                }
                ActionSpec::ScrollUp { value } | ActionSpec::ScrollDown { value } => {
                    if *value == 0 || *value > MAX_SCROLL_STEPS as u32 {
                        return Err(format!(
                            "{ctx}: scroll steps must be between 1 and {MAX_SCROLL_STEPS}"
                        ));
                    }
                }
                ActionSpec::Type {
                    value, delay_ms, ..
                } => {
                    if value.is_empty() {
                        return Err(format!("{ctx}: text must not be empty"));
                    }
                    if value.chars().count() > MAX_TYPE_CHARS {
                        return Err(format!("{ctx}: text exceeds {MAX_TYPE_CHARS} characters"));
                    }
                    if value.chars().any(char::is_control) {
                        return Err(format!("{ctx}: text must not contain control characters"));
                    }
                    if let Some(ms) = delay_ms
                        && *ms > MAX_CHAR_DELAY_MS
                    {
                        return Err(format!(
                            "{ctx}: char delay_ms must be <= {MAX_CHAR_DELAY_MS}"
                        ));
                    }
                }
                ActionSpec::Key { value } => {
                    parse_key_combo(value).map_err(|e| format!("{ctx}: {e}"))?;
                }
                ActionSpec::Wait { value } => {
                    if *value > MAX_WAIT_MS {
                        return Err(format!("{ctx}: wait must be <= {MAX_WAIT_MS} ms"));
                    }
                }
                ActionSpec::Screenshot {
                    output,
                    app,
                    monitor,
                    crop,
                    max_size,
                    full,
                } => {
                    if let Some(path) = output
                        && path.trim().is_empty()
                    {
                        return Err(format!("{ctx}: 'output' path must not be empty"));
                    }
                    if app.is_some() && monitor.is_some() {
                        return Err(format!("{ctx}: specify at most one of 'app' or 'monitor'"));
                    }
                    if let Some(id) = monitor
                        && *id == 0
                    {
                        return Err(format!("{ctx}: monitor id must be >= 1"));
                    }
                    if let Some(app_id) = app {
                        normalize_app_id(app_id).map_err(|e| format!("{ctx}: {e}"))?;
                    }
                    if let Some(c) = crop
                        && (c.width == 0 || c.height == 0)
                    {
                        return Err(format!("{ctx}: crop width and height must be > 0"));
                    }
                    if let Some(limit) = max_size
                        && *limit == 0
                    {
                        return Err(format!("{ctx}: max_size must be > 0"));
                    }
                    if *full && max_size.is_some() {
                        return Err(format!("{ctx}: 'full' cannot be combined with 'max_size'"));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_multi_block_automation() {
        let json = r#"{
            "delay_ms": 120,
            "mode": "human",
            "automations": [
                {
                    "monitor": 1,
                    "mode": "instant",
                    "actions": [
                        { "type": "focus", "value": "0x1A04F2" },
                        { "type": "move-click", "value": [123, 456], "button": "right", "mode": "human" },
                        { "type": "type", "value": "Hello, World!", "mode": "instant" },
                        { "type": "key", "value": "ctrl+enter" },
                        { "type": "wait", "value": 250 }
                    ]
                },
                {
                    "app": "1a04f2",
                    "actions": [
                        { "type": "scroll-down", "value": 3 },
                        { "type": "hold", "value": 500 },
                        { "type": "drag", "from": [10, 20], "to": [100, 200] },
                        { "type": "screenshot", "output": "after.png" },
                        { "type": "screenshot" }
                    ]
                }
            ]
        }"#;
        let file = parse_and_validate(json).unwrap();
        assert_eq!(file.mode, Some(ExecutionMode::Human));
        assert_eq!(file.automations[0].mode, Some(ExecutionMode::Instant));
        assert_eq!(
            file.automations[0].actions[1].mode(),
            Some(ExecutionMode::Human)
        );
        assert_eq!(
            file.automations[0].actions[2].mode(),
            Some(ExecutionMode::Instant)
        );
        assert_eq!(file.automations.len(), 2);
        assert_eq!(file.automations[0].actions.len(), 5);
        assert_eq!(file.automations[1].actions.len(), 5);
    }

    #[test]
    fn accepts_a_leading_bom() {
        let json = "\u{feff}{\"automations\":[{\"actions\":[{\"type\":\"wait\",\"value\":1}]}]}";
        assert!(parse_and_validate(json).is_ok());
    }

    #[test]
    fn accepts_every_window_op() {
        let json = r#"{ "automations": [{ "actions": [
            { "type": "window", "value": "0x1A", "op": "minimize" },
            { "type": "window", "value": "1a", "op": "maximize" },
            { "type": "window", "value": "1a", "op": "restore" },
            { "type": "window", "value": "1a", "op": "resize", "size": [800, 600] },
            { "type": "window", "value": "1a", "op": "snap", "slot": "bottom-right" },
            { "type": "window", "value": "1a", "op": "unsnap" },
            { "type": "window", "value": "1a", "op": "close" }
        ] }] }"#;
        assert_eq!(
            parse_and_validate(json).unwrap().automations[0]
                .actions
                .len(),
            7
        );
    }

    #[test]
    fn rejects_invalid_schemas_before_execution() {
        for bad in [
            r#"{ "automations": [] }"#,
            r#"{ "automations": [{ "actions": [] }] }"#,
            r#"{ "automations": [{ "monitor": 1, "app": "1a04f2", "actions": [{ "type": "wait", "value": 10 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "focus", "value": "not-hex" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "ui", "value": "not-hex" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "scroll-down", "value": 0 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "text", "value": "zz" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "text", "value": "1a", "lines": 0 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "text", "value": "1a", "lines": 1001 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "scroll-down", "value": 101 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "type", "value": "line1\nline2" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "key", "value": "ctrl+nope" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "hold", "value": 0 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "wait", "value": 10, "unknown": 1 }] }] }"#,
            r#"{ "mode": "turbo", "automations": [{ "actions": [{ "type": "wait", "value": 10 }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "type", "value": "hi", "mode": "fast" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "screenshot", "output": "   " }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "screenshot", "full": true, "max_size": 800 }] }] }"#,
            r#"{ "automations": [{ "map": "800x600", "actions": [{ "type": "click", "value": [1, 1] }] }] }"#,
            r#"{ "automations": [{ "abs": true, "map": "8x6:8x6+0,0", "actions": [{ "type": "click", "value": [1, 1] }] }] }"#,
            r#"{ "automations": [{ "map": "8x6:8x6+0,0", "actions": [{ "type": "click", "value": [1, 1], "monitor": 1 }] }] }"#,
            r#"{ "automations": [{ "map": "8x6:8x6+0,0", "actions": [{ "type": "drag", "from": [1, 1], "to": [2, 2], "app": "1a" }] }] }"#,
            r#"{ "automations": [{ "map": "8x6:8x6+0,0", "actions": [{ "type": "hold", "value": 5, "at": [1, 1], "abs": true }] }] }"#,
            r#"{ "automations": [{ "map": "8x6:8x6+0,0", "actions": [{ "type": "screenshot", "app": "1a" }] }] }"#,
            r#"{ "automations": [{ "map": "8x6:8x6+0,0", "actions": [{ "type": "click", "value": [8, 1] }] }] }"#,
            r#"{ "automations": [{ "map": "8x6:8x6+0,0", "actions": [{ "type": "drag", "from": [1, 1], "to": [1, 6] }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "resize" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "resize", "size": [0, 5] }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "resize", "size": [32768, 5] }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "resize", "size": [800] }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "maximize", "size": [800, 600] }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "snap" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "snap", "slot": "middle" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "minimize", "slot": "left" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "zz", "op": "unsnap" }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "close", "size": [800, 600] }] }] }"#,
            r#"{ "automations": [{ "actions": [{ "type": "window", "value": "1a", "op": "close", "slot": "left" }] }] }"#,
        ] {
            assert!(parse_and_validate(bad).is_err(), "{bad} should fail");
        }
    }
}
