//! Windows mouse that reaches every monitor.
//!
//! Enigo normalizes absolute moves against the primary display only, so absolute
//! moves are sent here with `MOUSEEVENTF_VIRTUALDESK`. Everything else is Enigo's.

use enigo::{
    Axis, Button, Coordinate, Direction, EVENT_MARKER, Enigo, InputError, InputResult, Key,
    Keyboard, Mouse,
};
use windows_sys::Win32::{
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint},
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
            MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, SendInput,
        },
        WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        },
    },
};

use crate::{input::Desktop, motion::Rect};

pub(crate) struct SystemMouse(pub Enigo);

/// Normalized 0..=65535 coordinate whose virtual-desktop mapping lands exactly on `position`.
///
/// Windows maps `normalized * extent / 65536` (rounded down) back to pixels, so rounding up
/// here selects the first normalized value that maps to the requested pixel.
fn normalize(position: i32, origin: i32, extent: i32) -> i32 {
    let offset = i64::from(position) - i64::from(origin);
    (offset * 65536 + i64::from(extent) - 1).div_euclid(i64::from(extent)) as i32
}

impl Keyboard for SystemMouse {
    fn fast_text(&mut self, text: &str) -> InputResult<Option<()>> {
        self.0.fast_text(text)
    }

    // Enigo's Windows `text` is its real implementation; the default would send single keys.
    fn text(&mut self, text: &str) -> InputResult<()> {
        self.0.text(text)
    }

    fn key(&mut self, key: Key, direction: Direction) -> InputResult<()> {
        self.0.key(key, direction)
    }

    fn raw(&mut self, scan: u16, direction: Direction) -> InputResult<()> {
        self.0.raw(scan, direction)
    }
}

impl Mouse for SystemMouse {
    fn button(&mut self, button: Button, direction: Direction) -> InputResult<()> {
        self.0.button(button, direction)
    }

    fn move_mouse(&mut self, x: i32, y: i32, coordinate: Coordinate) -> InputResult<()> {
        if coordinate != Coordinate::Abs {
            return self.0.move_mouse(x, y, coordinate);
        }
        let desktop = self.desktop()?;
        if !desktop.contains((x, y)) {
            return Err(InputError::InvalidInput("position is outside the desktop"));
        }
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: normalize(x, desktop.x, desktop.width),
                    dy: normalize(y, desktop.y, desktop.height),
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: EVENT_MARKER as usize,
                },
            },
        };
        // SAFETY: one fully initialized INPUT and its exact size are passed to SendInput.
        let sent = unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
        if sent == 1 {
            Ok(())
        } else {
            Err(InputError::Simulate("SendInput did not accept the move"))
        }
    }

    fn scroll(&mut self, length: i32, axis: Axis) -> InputResult<()> {
        self.0.scroll(length, axis)
    }

    fn main_display(&self) -> InputResult<(i32, i32)> {
        self.0.main_display()
    }

    fn location(&self) -> InputResult<(i32, i32)> {
        self.0.location()
    }
}

impl Desktop for SystemMouse {
    fn desktop(&self) -> InputResult<Rect> {
        // SAFETY: documented metrics queries; the caller's thread is per-monitor DPI aware.
        let rect = unsafe {
            Rect {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        };
        if rect.width <= 0 || rect.height <= 0 || rect.width > 65536 || rect.height > 65536 {
            return Err(InputError::Simulate("could not get the desktop dimensions"));
        }
        Ok(rect)
    }

    fn on_screen(&self, (x, y): (i32, i32)) -> bool {
        // SAFETY: a plain point query; no handle is retained.
        !unsafe {
            MonitorFromPoint(
                windows_sys::Win32::Foundation::POINT { x, y },
                MONITOR_DEFAULTTONULL,
            )
        }
        .is_null()
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalized_coordinates_round_trip_to_the_same_pixel() {
        // Windows maps back with floor(normalized * extent / 65536).
        for (origin, extent) in [
            (0, 1920),
            (-1920, 4480),
            (-2560, 5120),
            (0, 3840),
            (-1080, 3000),
            (-1, 2),
            (0, 1),
        ] {
            for pixel in origin..origin + extent {
                let norm = normalize(pixel, origin, extent);
                assert!((0..=65535).contains(&norm), "{norm} out of range");
                let back = (i64::from(norm) * i64::from(extent)) / 65536 + i64::from(origin);
                assert_eq!(back, i64::from(pixel), "origin {origin} extent {extent}");
            }
        }
    }
}
