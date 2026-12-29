//! Platform seam for desktop discovery, window control, and capture, with the Windows
//! implementation and an unsupported-platform stub.

use std::path::Path;

use crate::{
    cancel::CancelFlag,
    runner::{ResolvedRect, ScreenshotResult},
    schema::CropSpec,
    ui::UiElement,
    window_ops::{WindowOp, WindowState},
};

pub(crate) trait PlatformBackend {
    fn resolve_monitor(&self, id: u32) -> Result<ResolvedRect, String>;
    fn resolve_app(&self, id: &str) -> Result<ResolvedRect, String>;
    fn focus_app(&self, id: &str, cancel: &CancelFlag) -> Result<String, String>;
    fn window_state(&self, id: &str) -> Result<WindowState, String>;
    fn is_foreground(&self, id: &str) -> Result<bool, String>;
    /// Minimize, maximize, restore, resize, or close; returns the settled state.
    fn window_op(
        &self,
        id: &str,
        op: WindowOp,
        size: Option<[u32; 2]>,
        cancel: &CancelFlag,
    ) -> Result<WindowState, String>;
    /// Every control of the window, unfiltered; read-only.
    fn ui_elements(&self, id: &str, cancel: &CancelFlag) -> Result<Vec<UiElement>, String>;
    /// Raw buffer text of each visible pane of a terminal window; read-only.
    fn terminal_text(&self, id: &str, cancel: &CancelFlag) -> Result<Vec<String>, String>;
    fn screenshot_app(
        &self,
        id: &str,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        full: bool,
        cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String>;
    fn screenshot_monitor(
        &self,
        id: u32,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        full: bool,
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

    fn ui_elements(&self, id: &str, cancel: &CancelFlag) -> Result<Vec<UiElement>, String> {
        crate::ui::query(crate::desktop::resolve_window(id)?.hwnd, cancel)
    }

    fn terminal_text(&self, id: &str, cancel: &CancelFlag) -> Result<Vec<String>, String> {
        let target = crate::desktop::resolve_window(id)?;
        let element_class = match target.class() {
            // Windows Terminal also exposes tab titles as text; only panes are wanted.
            "CASCADIA_HOSTING_WINDOW_CLASS" => Some("TermControl"),
            "ConsoleWindowClass" => None,
            _ => return Err(format!("Window {} is not a terminal", target.id)),
        };
        let panes = crate::ui::query_text(target.hwnd, element_class, cancel)?;
        if panes.is_empty() {
            let hint = if crate::session::is_elevated() {
                ""
            } else {
                "; for an administrator window, use 'kmm session start'"
            };
            return Err(format!("Window {} has no readable text{hint}", target.id));
        }
        Ok(panes)
    }

    fn screenshot_app(
        &self,
        id: &str,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        full: bool,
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
            full,
            cancel,
        )?;
        Ok(ScreenshotResult {
            output: meta.output,
            target: meta.target,
            width: meta.width,
            height: meta.height,
            map: meta.map,
        })
    }

    fn screenshot_monitor(
        &self,
        id: u32,
        output: &Path,
        crop: Option<CropSpec>,
        max_size: Option<u32>,
        full: bool,
        cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        let monitors = crate::desktop::list_monitors()?;
        let mon = monitors.by_id(id)?;
        let meta = crate::capture::capture_monitor_to_file(
            mon,
            output,
            crop.map(Into::into),
            max_size,
            full,
            cancel,
        )?;
        Ok(ScreenshotResult {
            output: meta.output,
            target: meta.target,
            width: meta.width,
            height: meta.height,
            map: meta.map,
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

    fn ui_elements(&self, _id: &str, _cancel: &CancelFlag) -> Result<Vec<UiElement>, String> {
        Err("ui currently requires Windows".into())
    }

    fn terminal_text(&self, _id: &str, _cancel: &CancelFlag) -> Result<Vec<String>, String> {
        Err("text currently requires Windows".into())
    }

    fn screenshot_app(
        &self,
        _id: &str,
        _output: &Path,
        _crop: Option<CropSpec>,
        _max_size: Option<u32>,
        _full: bool,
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
        _full: bool,
        _cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        Err("Monitor screenshots currently require Windows".into())
    }
}
