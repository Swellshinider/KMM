//! Window state model: detection from geometry and the verified Win+Arrow snap graph.
//! Pure and cross-platform; the Windows API calls live in `desktop.rs`.

use std::{collections::VecDeque, fmt};

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use crate::motion::Rect;

/// Message of a denied foreground request; the only failure `snap`/`unsnap` retries.
pub(crate) const FOCUS_DENIED: &str =
    "Windows denied focus or the selected window did not become foreground within 2s";

/// Pixels of slack when matching a window to a snap rectangle (DWM frame rounding).
#[cfg(windows)]
const SNAP_TOLERANCE_PX: i32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WindowState {
    Normal,
    Minimized,
    Maximized,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    /// Only the result of `close`; `classify` never returns it, so `apps` never lists it.
    Closed,
}

impl WindowState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Minimized => "minimized",
            Self::Maximized => "maximized",
            Self::Left => "left",
            Self::Right => "right",
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
            Self::Closed => "closed",
        }
    }
}

impl fmt::Display for WindowState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A docked position a window can be snapped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SnapSlot {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl SnapSlot {
    pub(crate) fn state(self) -> WindowState {
        match self {
            Self::Left => WindowState::Left,
            Self::Right => WindowState::Right,
            Self::TopLeft => WindowState::TopLeft,
            Self::TopRight => WindowState::TopRight,
            Self::BottomLeft => WindowState::BottomLeft,
            Self::BottomRight => WindowState::BottomRight,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WindowOp {
    Minimize,
    Maximize,
    Restore,
    Resize,
    Snap,
    Unsnap,
    Close,
}

impl WindowOp {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Restore => "restore",
            Self::Resize => "resize",
            Self::Snap => "snap",
            Self::Unsnap => "unsnap",
            Self::Close => "close",
        }
    }
}

#[cfg(windows)]
fn slot_rect(slot: SnapSlot, work: Rect) -> Rect {
    let (hw, hh) = (work.width / 2, work.height / 2);
    let (rw, rh) = (work.width - hw, work.height - hh);
    let (cx, cy) = (work.x + hw, work.y + hh);
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    match slot {
        SnapSlot::Left => rect(work.x, work.y, hw, work.height),
        SnapSlot::Right => rect(cx, work.y, rw, work.height),
        SnapSlot::TopLeft => rect(work.x, work.y, hw, hh),
        SnapSlot::TopRight => rect(cx, work.y, rw, hh),
        SnapSlot::BottomLeft => rect(work.x, cy, hw, rh),
        SnapSlot::BottomRight => rect(cx, cy, rw, rh),
    }
}

/// Windows exposes no "is snapped" flag, so docking is inferred by matching the visible
/// frame against the halves and quarters of the monitor work area.
#[cfg(windows)]
pub(crate) fn classify(bounds: Rect, work: Rect, minimized: bool, maximized: bool) -> WindowState {
    if minimized {
        return WindowState::Minimized;
    }
    if maximized {
        return WindowState::Maximized;
    }
    let close = |a: i32, b: i32| (a - b).abs() <= SNAP_TOLERANCE_PX;
    use clap::ValueEnum;
    SnapSlot::value_variants()
        .iter()
        .find(|slot| {
            let r = slot_rect(**slot, work);
            close(bounds.x, r.x)
                && close(bounds.y, r.y)
                && close(bounds.width, r.width)
                && close(bounds.height, r.height)
        })
        .map_or(WindowState::Normal, |slot| slot.state())
}

/// Win+Arrow transitions verified on Windows 11 build 26200 (single monitor). Edges that
/// wrap to another monitor or minimize the window are deliberately omitted; a window's
/// pre-snap rectangle is restored by the opposite arrow.
fn key_edges(from: WindowState) -> &'static [(&'static str, WindowState)] {
    use WindowState::*;
    match from {
        Normal => &[("win+left", Left), ("win+right", Right)],
        Left => &[
            ("win+right", Normal),
            ("win+up", TopLeft),
            ("win+down", BottomLeft),
        ],
        Right => &[
            ("win+left", Normal),
            ("win+up", TopRight),
            ("win+down", BottomRight),
        ],
        TopLeft => &[("win+down", Left)],
        TopRight => &[("win+down", Right)],
        BottomLeft => &[("win+up", Left), ("win+right", BottomRight)],
        BottomRight => &[("win+up", Right), ("win+left", BottomLeft)],
        Maximized => &[("win+down", Normal)],
        Minimized | Closed => &[],
    }
}

/// Shortest verified key sequence from `from` to `to`, as `(combo, expected state)` steps.
pub(crate) fn snap_path(
    from: WindowState,
    to: WindowState,
) -> Result<Vec<(&'static str, WindowState)>, String> {
    let mut prev: Vec<(WindowState, &'static str, WindowState)> = Vec::new();
    let mut seen = vec![from];
    let mut queue = VecDeque::from([from]);
    while let Some(state) = queue.pop_front() {
        if state == to {
            let mut path = Vec::new();
            let mut cur = to;
            while let Some(&(before, key, _)) = prev.iter().find(|(_, _, after)| *after == cur) {
                path.push((key, cur));
                cur = before;
            }
            path.reverse();
            return Ok(path);
        }
        for &(key, next) in key_edges(state) {
            if !seen.contains(&next) {
                seen.push(next);
                prev.push((state, key, next));
                queue.push_back(next);
            }
        }
    }
    Err(format!("No verified key path from {from} to {to}"))
}

#[cfg(test)]
#[path = "window_ops_tests.rs"]
mod tests;
