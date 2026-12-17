use std::time::{Duration, Instant};

use enigo::{
    Axis, Button, Coordinate, Direction, Enigo, InputResult, Key, Keyboard, Mouse, Settings,
};
use serde::Serialize;

use crate::{
    cancel::{CancelFlag, sleep_cancellable},
    motion::{Rect, plan_motion, validate_position},
    schema::{ExecutionMode, MAX_MOVE_DURATION_MS, MIN_MOVE_DURATION_MS},
    typing::{
        DEFAULT_HUMAN_CHAR_DELAY_MS, Rng, human_char_delay, keyboard_neighbors, pick_typo_char,
        typo_correct_delay, typo_notice_delay,
    },
};

pub(crate) const MAX_HOLD_MS: u64 = 30_000;
const INSTANT_DRAG_SETTLE: Duration = Duration::from_millis(50);
pub(crate) const MAX_SCROLL_STEPS: i32 = 100;
pub(crate) const MAX_TYPE_CHARS: usize = 10_000;
pub(crate) const MAX_CHAR_DELAY_MS: u64 = 5_000;
const DOUBLE_CLICK_GAP: Duration = Duration::from_millis(45);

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
    // SAFETY: the documented constant changes only this thread's DPI awareness context.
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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct Position {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub desktop: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyCombo {
    pub modifiers: Vec<Key>,
    pub key: Key,
}

pub(crate) fn parse_key_combo(spec: &str) -> Result<KeyCombo, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err("Key combo must not be empty".into());
    }
    let parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return Err(format!("Invalid key combo '{spec}'"));
    }
    let mut modifiers = Vec::new();
    let mut main_key: Option<Key> = None;

    for (idx, part) in parts.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        let is_last = idx + 1 == parts.len();
        if let Some(modifier) = parse_modifier(&lower) {
            if is_last && main_key.is_none() {
                return Err(format!(
                    "Key combo '{spec}' requires a non-modifier key (e.g. ctrl+a)"
                ));
            }
            if modifiers.contains(&modifier) {
                return Err(format!("Duplicate modifier '{part}' in key combo '{spec}'"));
            }
            modifiers.push(modifier);
        } else if is_last {
            main_key = Some(
                parse_main_key(&lower)
                    .ok_or_else(|| format!("Unknown key '{part}' in key combo '{spec}'"))?,
            );
        } else {
            return Err(format!(
                "'{part}' is not a modifier in key combo '{spec}'; modifiers must come before the key"
            ));
        }
    }

    let key = main_key.ok_or_else(|| format!("Key combo '{spec}' requires a key"))?;
    Ok(KeyCombo { modifiers, key })
}

fn parse_modifier(name: &str) -> Option<Key> {
    match name {
        "ctrl" | "control" => Some(Key::Control),
        "alt" | "option" => Some(Key::Alt),
        "shift" => Some(Key::Shift),
        "win" | "meta" | "super" | "cmd" => Some(Key::Meta),
        _ => None,
    }
}

fn parse_main_key(name: &str) -> Option<Key> {
    let named = match name {
        "enter" | "return" => Some(Key::Return),
        "tab" => Some(Key::Tab),
        "esc" | "escape" => Some(Key::Escape),
        "space" => Some(Key::Space),
        "backspace" | "bs" => Some(Key::Backspace),
        "delete" | "del" => Some(Key::Delete),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" | "pgup" => Some(Key::PageUp),
        "pagedown" | "pgdn" => Some(Key::PageDown),
        "up" => Some(Key::UpArrow),
        "down" => Some(Key::DownArrow),
        "left" => Some(Key::LeftArrow),
        "right" => Some(Key::RightArrow),
        "capslock" => Some(Key::CapsLock),
        "f1" => Some(Key::F1),
        "f2" => Some(Key::F2),
        "f3" => Some(Key::F3),
        "f4" => Some(Key::F4),
        "f5" => Some(Key::F5),
        "f6" => Some(Key::F6),
        "f7" => Some(Key::F7),
        "f8" => Some(Key::F8),
        "f9" => Some(Key::F9),
        "f10" => Some(Key::F10),
        "f11" => Some(Key::F11),
        "f12" => Some(Key::F12),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let mut chars = name.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if ch.is_ascii_alphanumeric() {
        return Some(alphanumeric_key(ch));
    }
    None
}

fn alphanumeric_key(ch: char) -> Key {
    #[cfg(windows)]
    {
        match ch {
            'a' => Key::A,
            'b' => Key::B,
            'c' => Key::C,
            'd' => Key::D,
            'e' => Key::E,
            'f' => Key::F,
            'g' => Key::G,
            'h' => Key::H,
            'i' => Key::I,
            'j' => Key::J,
            'k' => Key::K,
            'l' => Key::L,
            'm' => Key::M,
            'n' => Key::N,
            'o' => Key::O,
            'p' => Key::P,
            'q' => Key::Q,
            'r' => Key::R,
            's' => Key::S,
            't' => Key::T,
            'u' => Key::U,
            'v' => Key::V,
            'w' => Key::W,
            'x' => Key::X,
            'y' => Key::Y,
            'z' => Key::Z,
            '0' => Key::Num0,
            '1' => Key::Num1,
            '2' => Key::Num2,
            '3' => Key::Num3,
            '4' => Key::Num4,
            '5' => Key::Num5,
            '6' => Key::Num6,
            '7' => Key::Num7,
            '8' => Key::Num8,
            '9' => Key::Num9,
            _ => Key::Unicode(ch),
        }
    }
    #[cfg(not(windows))]
    {
        Key::Unicode(ch)
    }
}

struct MouseContext {
    display: (i32, i32),
    desktop: Rect,
    start: (i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TypeStats {
    pub chars: usize,
    pub typos: usize,
}

/// Synchronous, cancellable input engine shared by single commands and batch runs.
pub(crate) struct InputEngine<M: Desktop> {
    mouse: M,
    rng: Rng,
}

impl<M: Desktop> InputEngine<M> {
    pub(crate) fn new(mouse: M) -> Self {
        Self {
            mouse,
            rng: Rng::from_entropy(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_seed(mouse: M, seed: u64) -> Self {
        Self {
            mouse,
            rng: Rng::from_seed(seed),
        }
    }

    fn read_context(&self) -> Result<MouseContext, String> {
        let display = self.mouse.main_display().map_err(|e| e.to_string())?;
        let desktop = self.mouse.desktop().map_err(|e| e.to_string())?;
        validate_position((desktop.x, desktop.y), desktop)?;
        let start = self.mouse.location().map_err(|e| e.to_string())?;
        Ok(MouseContext {
            display,
            desktop,
            start,
        })
    }

    fn ensure_on_screen(
        &self,
        point: (i32, i32),
        desktop: Rect,
        label: &str,
    ) -> Result<(), String> {
        validate_position(point, desktop)?;
        if !self.mouse.on_screen(point) {
            return Err(format!("{label} must be on a display"));
        }
        Ok(())
    }

    fn current_position(&self, display: (i32, i32), desktop: Rect) -> Result<Position, String> {
        let (x, y) = self.mouse.location().map_err(|e| e.to_string())?;
        Ok(Position {
            x,
            y,
            width: display.0,
            height: display.1,
            desktop,
        })
    }

    pub(crate) fn position(&self) -> Result<Position, String> {
        let MouseContext {
            display,
            desktop,
            start: (x, y),
        } = self.read_context()?;
        Ok(Position {
            x,
            y,
            width: display.0,
            height: display.1,
            desktop,
        })
    }

    pub(crate) fn move_to(
        &mut self,
        x: i32,
        y: i32,
        duration_ms: Option<u64>,
        mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<Position, String> {
        check_cancel(cancel)?;
        let MouseContext {
            display,
            desktop,
            start,
        } = self.read_context()?;
        self.ensure_on_screen(start, desktop, "Cursor")?;
        self.ensure_on_screen((x, y), desktop, "Position")?;
        self.move_to_target(start, (x, y), desktop, duration_ms, mode, cancel)?;
        self.current_position(display, desktop)
    }

    fn move_to_target(
        &mut self,
        start: (i32, i32),
        target: (i32, i32),
        desktop: Rect,
        duration_ms: Option<u64>,
        mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<(), String> {
        if duration_ms
            .is_some_and(|ms| !(MIN_MOVE_DURATION_MS..=MAX_MOVE_DURATION_MS).contains(&ms))
        {
            return Err(format!(
                "Duration must be between {MIN_MOVE_DURATION_MS} and {MAX_MOVE_DURATION_MS} milliseconds"
            ));
        }
        if start == target {
            return Ok(());
        }
        match mode {
            ExecutionMode::Human => {
                self.move_along_curve(start, target, desktop, duration_ms, cancel)
            }
            ExecutionMode::Instant => {
                check_cancel(cancel)?;
                self.mouse
                    .move_mouse(target.0, target.1, Coordinate::Abs)
                    .map_err(|e| e.to_string())
            }
        }
    }

    fn move_along_curve(
        &mut self,
        start: (i32, i32),
        target: (i32, i32),
        desktop: Rect,
        duration_ms: Option<u64>,
        cancel: &CancelFlag,
    ) -> Result<(), String> {
        let steps = plan_motion(start, target, desktop, duration_ms)?;
        let began = Instant::now();
        for step in steps.into_iter().skip(1) {
            let deadline = began + step.at;
            let remaining = deadline.saturating_duration_since(Instant::now());
            sleep_cancellable(remaining, cancel)?;
            check_cancel(cancel)?;
            self.mouse
                .move_mouse(step.x, step.y, Coordinate::Abs)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn press_and_release_button(&mut self, button: Button) -> Result<(), String> {
        let pressed = self.mouse.button(button, Direction::Press);
        // A failed OS call may still have pressed the button, so always release it.
        let released = self.mouse.button(button, Direction::Release);
        if released.is_err() {
            let _ = self.mouse.button(button, Direction::Release);
        }
        pressed.map_err(|e| e.to_string())?;
        released.map_err(|e| e.to_string())?;
        Ok(())
    }

    fn release_button_defensively(&mut self, button: Button) -> Result<(), String> {
        let released = self.mouse.button(button, Direction::Release);
        if released.is_err() {
            let _ = self.mouse.button(button, Direction::Release);
        }
        released.map_err(|e| e.to_string())
    }

    pub(crate) fn click(
        &mut self,
        button: Button,
        cancel: &CancelFlag,
    ) -> Result<Position, String> {
        check_cancel(cancel)?;
        let MouseContext {
            display,
            desktop,
            start,
        } = self.read_context()?;
        self.ensure_on_screen(start, desktop, "Cursor")?;
        check_cancel(cancel)?;
        self.press_and_release_button(button)?;
        Ok(Position {
            x: start.0,
            y: start.1,
            width: display.0,
            height: display.1,
            desktop,
        })
    }

    pub(crate) fn double_click(
        &mut self,
        button: Button,
        cancel: &CancelFlag,
    ) -> Result<Position, String> {
        check_cancel(cancel)?;
        let MouseContext {
            display,
            desktop,
            start,
        } = self.read_context()?;
        self.ensure_on_screen(start, desktop, "Cursor")?;
        check_cancel(cancel)?;
        self.press_and_release_button(button)?;
        sleep_cancellable(DOUBLE_CLICK_GAP, cancel)?;
        self.press_and_release_button(button)?;
        Ok(Position {
            x: start.0,
            y: start.1,
            width: display.0,
            height: display.1,
            desktop,
        })
    }

    pub(crate) fn hold(
        &mut self,
        button: Button,
        duration_ms: u64,
        cancel: &CancelFlag,
    ) -> Result<Position, String> {
        if !(1..=MAX_HOLD_MS).contains(&duration_ms) {
            return Err(format!(
                "Hold duration must be between 1 and {MAX_HOLD_MS} milliseconds"
            ));
        }
        check_cancel(cancel)?;
        let MouseContext {
            display,
            desktop,
            start,
        } = self.read_context()?;
        self.ensure_on_screen(start, desktop, "Cursor")?;
        check_cancel(cancel)?;
        let pressed = self.mouse.button(button, Direction::Press);
        let hold_result = if pressed.is_ok() {
            sleep_cancellable(Duration::from_millis(duration_ms), cancel)
        } else {
            Ok(())
        };
        let released = self.release_button_defensively(button);
        pressed.map_err(|e| e.to_string())?;
        hold_result?;
        released?;
        Ok(Position {
            x: start.0,
            y: start.1,
            width: display.0,
            height: display.1,
            desktop,
        })
    }

    pub(crate) fn drag(
        &mut self,
        from: (i32, i32),
        to: (i32, i32),
        button: Button,
        duration_ms: Option<u64>,
        mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<Position, String> {
        check_cancel(cancel)?;
        let MouseContext {
            display,
            desktop,
            start,
        } = self.read_context()?;
        self.ensure_on_screen(start, desktop, "Cursor")?;
        self.ensure_on_screen(from, desktop, "Drag start")?;
        self.ensure_on_screen(to, desktop, "Drag end")?;
        self.move_to_target(start, from, desktop, None, mode, cancel)?;
        check_cancel(cancel)?;
        let pressed = self.mouse.button(button, Direction::Press);
        let drag_result = if pressed.is_ok() {
            self.drag_motion(from, to, desktop, duration_ms, mode, cancel)
        } else {
            Ok(())
        };
        let released = self.release_button_defensively(button);
        pressed.map_err(|e| e.to_string())?;
        drag_result?;
        released?;
        self.current_position(display, desktop)
    }

    /// Moves with the button held. A single jump with no pause is dropped by apps and the
    /// shell (e.g. window title bars), so `instant` mode lets the press and the move settle.
    fn drag_motion(
        &mut self,
        from: (i32, i32),
        to: (i32, i32),
        desktop: Rect,
        duration_ms: Option<u64>,
        mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<(), String> {
        if mode == ExecutionMode::Instant {
            sleep_cancellable(INSTANT_DRAG_SETTLE, cancel)?;
        }
        self.move_to_target(from, to, desktop, duration_ms, mode, cancel)?;
        if mode == ExecutionMode::Instant {
            sleep_cancellable(INSTANT_DRAG_SETTLE, cancel)?;
        }
        Ok(())
    }

    pub(crate) fn scroll(
        &mut self,
        amount: i32,
        axis: Axis,
        cancel: &CancelFlag,
    ) -> Result<Position, String> {
        if amount == 0 || !(-MAX_SCROLL_STEPS..=MAX_SCROLL_STEPS).contains(&amount) {
            return Err(format!(
                "Scroll amount must be non-zero and between -{MAX_SCROLL_STEPS} and {MAX_SCROLL_STEPS} steps"
            ));
        }
        check_cancel(cancel)?;
        let MouseContext {
            display,
            desktop,
            start,
        } = self.read_context()?;
        self.ensure_on_screen(start, desktop, "Cursor")?;
        for _ in 0..amount.unsigned_abs() {
            check_cancel(cancel)?;
            self.mouse
                .scroll(amount.signum(), axis)
                .map_err(|e| e.to_string())?;
        }
        Ok(Position {
            x: start.0,
            y: start.1,
            width: display.0,
            height: display.1,
            desktop,
        })
    }

    pub(crate) fn type_text(
        &mut self,
        text: &str,
        char_delay_ms: Option<u64>,
        mode: ExecutionMode,
        cancel: &CancelFlag,
    ) -> Result<TypeStats, String> {
        if text.is_empty() {
            return Err("Text must not be empty".into());
        }
        let count = text.chars().count();
        if count > MAX_TYPE_CHARS {
            return Err(format!("Text exceeds {MAX_TYPE_CHARS} characters"));
        }
        if text.chars().any(char::is_control) {
            return Err("Text must not contain control characters".into());
        }
        if let Some(ms) = char_delay_ms
            && ms > MAX_CHAR_DELAY_MS
        {
            return Err(format!(
                "Character delay must be at most {MAX_CHAR_DELAY_MS} milliseconds"
            ));
        }

        let mut buffer = [0u8; 4];
        match mode {
            ExecutionMode::Instant => {
                // Fixed (no jitter) delay between characters; 0 ms unless explicitly set.
                let delay = Duration::from_millis(char_delay_ms.unwrap_or(0));
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    check_cancel(cancel)?;
                    self.mouse
                        .text(c.encode_utf8(&mut buffer))
                        .map_err(|e| e.to_string())?;
                    if !delay.is_zero() && chars.peek().is_some() {
                        sleep_cancellable(delay, cancel)?;
                    }
                }
                Ok(TypeStats {
                    chars: count,
                    typos: 0,
                })
            }
            ExecutionMode::Human => {
                let base_ms = char_delay_ms.unwrap_or(DEFAULT_HUMAN_CHAR_DELAY_MS);
                let mut typos = 0usize;
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    check_cancel(cancel)?;
                    if keyboard_neighbors(c).is_some()
                        && self.rng.should_typo()
                        && let Some(wrong) = pick_typo_char(c, &mut self.rng)
                    {
                        self.mouse
                            .text(wrong.encode_utf8(&mut buffer))
                            .map_err(|e| e.to_string())?;
                        typos += 1;
                        let notice = typo_notice_delay(base_ms, &mut self.rng);
                        if !notice.is_zero() {
                            sleep_cancellable(notice, cancel)?;
                        }
                        check_cancel(cancel)?;
                        self.mouse
                            .key(Key::Backspace, Direction::Click)
                            .map_err(|e| e.to_string())?;
                        let correct = typo_correct_delay(base_ms, &mut self.rng);
                        if !correct.is_zero() {
                            sleep_cancellable(correct, cancel)?;
                        }
                        check_cancel(cancel)?;
                    }
                    self.mouse
                        .text(c.encode_utf8(&mut buffer))
                        .map_err(|e| e.to_string())?;
                    if chars.peek().is_some() {
                        let delay = human_char_delay(base_ms, c, &mut self.rng);
                        if !delay.is_zero() {
                            sleep_cancellable(delay, cancel)?;
                        }
                    }
                }
                Ok(TypeStats {
                    chars: count,
                    typos,
                })
            }
        }
    }

    pub(crate) fn key_combo(
        &mut self,
        combo: &KeyCombo,
        cancel: &CancelFlag,
    ) -> Result<(), String> {
        check_cancel(cancel)?;
        let mut pressed_mods = Vec::with_capacity(combo.modifiers.len());
        let mut action_err: Option<String> = None;

        for &modifier in &combo.modifiers {
            if let Err(err) = check_cancel(cancel) {
                action_err = Some(err);
                break;
            }
            match self.mouse.key(modifier, Direction::Press) {
                Ok(()) => pressed_mods.push(modifier),
                Err(err) => {
                    // Press may have partially taken effect; include it for defensive release.
                    pressed_mods.push(modifier);
                    action_err = Some(err.to_string());
                    break;
                }
            }
        }

        if action_err.is_none() {
            if let Err(err) = check_cancel(cancel) {
                action_err = Some(err);
            } else if let Err(err) = self.mouse.key(combo.key, Direction::Click) {
                action_err = Some(err.to_string());
            }
        }

        let mut release_err: Option<String> = None;
        for modifier in pressed_mods.into_iter().rev() {
            if let Err(err) = self.mouse.key(modifier, Direction::Release) {
                let _ = self.mouse.key(modifier, Direction::Release);
                if release_err.is_none() {
                    release_err = Some(err.to_string());
                }
            }
        }

        if let Some(err) = action_err {
            return Err(err);
        }
        if let Some(err) = release_err {
            return Err(err);
        }
        Ok(())
    }
}

fn check_cancel(cancel: &CancelFlag) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Operation cancelled".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
