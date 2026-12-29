//! Reads windows as text through Windows UI Automation. Read-only: nothing is invoked,
//! focused, or set. `kmm ui` requests element names only, never field values; `kmm text`
//! reads the buffer of terminal windows and nothing else.

use serde::Serialize;

use crate::{
    backend::PlatformBackend, cancel::CancelFlag, motion::Rect, output::sanitize_cell,
    runner::ResolvedRect, view::CoordMap,
};

const MAX_ROWS: usize = 100;
const MAX_NAME_CHARS: usize = 60;
/// Generous because a browser may build its accessibility tree during the first query.
#[cfg(windows)]
const QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// One element as reported by the platform, in physical virtual-desktop pixels.
#[derive(Debug, Clone)]
pub(crate) struct UiElement {
    /// UI Automation control type id.
    pub control_type: i32,
    pub name: String,
    pub bounds: Rect,
    pub enabled: bool,
    pub offscreen: bool,
}

/// `x`,`y` is the element center in default-screenshot pixels, ready to click with `--app`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct UiItem {
    pub role: &'static str,
    pub name: String,
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UiListing {
    pub items: Vec<UiItem>,
    /// Matches left out by the row cap.
    pub more: usize,
}

/// Name of an interactive control type (or of plain text when `all`); `None` is not listed.
fn role(control_type: i32, all: bool) -> Option<&'static str> {
    Some(match control_type {
        50000 => "button",
        50002 => "checkbox",
        50003 => "combobox",
        50004 => "edit",
        50005 => "link",
        50007 => "listitem",
        50011 => "menuitem",
        50013 => "radio",
        50015 => "slider",
        50016 => "spinner",
        50019 => "tab",
        50020 if all => "text",
        50024 => "treeitem",
        50029 => "dataitem",
        50030 => "document",
        50031 => "splitbutton",
        50035 => "header",
        _ => return None,
    })
}

fn list(elements: &[UiElement], window: &ResolvedRect, find: Option<&str>, all: bool) -> UiListing {
    // The needle is sanitized like the names, so text copied from a listing matches.
    let needle = find.map(|text| sanitize_cell(text).to_lowercase());
    let map = CoordMap::view(window.width, window.height);
    let mut items: Vec<UiItem> = elements
        .iter()
        .filter(|e| e.enabled && !e.offscreen && e.bounds.width > 0 && e.bounds.height > 0)
        .filter_map(|e| {
            let role = role(e.control_type, all)?;
            let name = sanitize_cell(&e.name);
            if role == "text" && name.is_empty()
                || needle
                    .as_ref()
                    .is_some_and(|needle| !name.to_lowercase().contains(needle))
            {
                return None;
            }
            let center = |origin: i32, size: i32, window: i32| {
                i64::from(origin) + i64::from(size) / 2 - i64::from(window)
            };
            let (x, y) = map.to_image(
                center(e.bounds.x, e.bounds.width, window.x),
                center(e.bounds.y, e.bounds.height, window.y),
            );
            let inside =
                (0..i64::from(map.img.0)).contains(&x) && (0..i64::from(map.img.1)).contains(&y);
            inside.then(|| UiItem {
                role,
                name: name.chars().take(MAX_NAME_CHARS).collect(),
                x,
                y,
            })
        })
        .collect();
    let more = items.len().saturating_sub(MAX_ROWS);
    items.truncate(MAX_ROWS);
    UiListing { items, more }
}

/// Last `lines` lines of a terminal buffer, without column padding or trailing blank rows.
fn tail(raw: &str, lines: usize) -> String {
    let rows: Vec<String> = raw
        .lines()
        .map(|row| {
            let row: String = row
                .chars()
                .map(|c| if c == '\t' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .collect();
            row.trim_end().to_string()
        })
        .collect();
    let end = rows
        .iter()
        .rposition(|row| !row.is_empty())
        .map_or(0, |i| i + 1);
    rows[end.saturating_sub(lines)..end].join("\n")
}

/// The last `lines` lines of each visible pane of terminal window `id`.
pub(crate) fn read_text(
    backend: &impl PlatformBackend,
    id: &str,
    lines: u32,
    cancel: &CancelFlag,
) -> Result<Vec<String>, String> {
    Ok(backend
        .terminal_text(id, cancel)?
        .iter()
        .map(|raw| tail(raw, lines as usize))
        .collect())
}

/// Lists the controls of window `id` whose name contains `find`; `all` adds plain text.
pub(crate) fn read(
    backend: &impl PlatformBackend,
    id: &str,
    find: Option<&str>,
    all: bool,
    cancel: &CancelFlag,
) -> Result<UiListing, String> {
    let window = backend.resolve_app(id)?;
    let elements = backend.ui_elements(id, cancel)?;
    if backend.resolve_app(id)? != window {
        return Err(format!(
            "Window {id} moved or resized while it was being read; its coordinates are unknown"
        ));
    }
    Ok(list(&elements, &window, find, all))
}

/// Queries every control of the window on a helper thread, so a hung application cannot hang
/// KMM; an abandoned thread dies with the process.
#[cfg(windows)]
pub(crate) fn query(hwnd: usize, cancel: &CancelFlag) -> Result<Vec<UiElement>, String> {
    with_deadline(QUERY_TIMEOUT, cancel, move || {
        // DPI awareness and COM initialization are both per thread.
        crate::input::use_physical_pixels()?;
        let _apartment = crate::capture::Apartment::new()?;
        query_tree(hwnd).map_err(|e| format!("Cannot read the window's controls: {e}"))
    })
}

/// Text of every UI Automation text element of the window, limited to `element_class` if given.
#[cfg(windows)]
pub(crate) fn query_text(
    hwnd: usize,
    element_class: Option<&'static str>,
    cancel: &CancelFlag,
) -> Result<Vec<String>, String> {
    with_deadline(QUERY_TIMEOUT, cancel, move || {
        crate::input::use_physical_pixels()?;
        let _apartment = crate::capture::Apartment::new()?;
        text_tree(hwnd, element_class).map_err(|e| format!("Cannot read the window's text: {e}"))
    })
}

#[cfg(windows)]
fn text_tree(hwnd: usize, element_class: Option<&str>) -> windows::core::Result<Vec<String>> {
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationTextPattern, TreeScope_Subtree,
            UIA_TextPatternId,
        },
    };

    // SAFETY: COM is initialized on this thread for longer than these local interfaces live, and
    // UI Automation validates the borrowed window handle.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let found = automation
            .ElementFromHandle(HWND(hwnd as *mut _))?
            .FindAll(TreeScope_Subtree, &automation.CreateTrueCondition()?)?;
        let mut panes = Vec::new();
        for index in 0..found.Length()? {
            let element = found.GetElement(index)?;
            if let Some(class) = element_class
                && element.CurrentClassName()? != class
            {
                continue;
            }
            // Most elements have no text pattern; that is not an error.
            let Ok(pattern) =
                element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            else {
                continue;
            };
            panes.push(pattern.DocumentRange()?.GetText(-1)?.to_string());
        }
        Ok(panes)
    }
}

#[cfg(windows)]
fn with_deadline<T: Send + 'static>(
    timeout: std::time::Duration,
    cancel: &CancelFlag,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    use std::{sync::mpsc, time::Duration, time::Instant};

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "The application did not list its controls within {timeout:?}; use a screenshot"
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("The control query stopped unexpectedly".into());
            }
        }
    }
}

#[cfg(windows)]
fn query_tree(hwnd: usize) -> windows::core::Result<Vec<UiElement>> {
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Accessibility::{
            AutomationElementMode_None, CUIAutomation, IUIAutomation, TreeScope_Descendants,
            UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId, UIA_NamePropertyId,
        },
    };

    // SAFETY: COM is initialized on this thread for longer than these local interfaces live, and
    // UI Automation validates the borrowed window handle.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let cache = automation.CreateCacheRequest()?;
        for property in [
            UIA_NamePropertyId,
            UIA_ControlTypePropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
        ] {
            cache.AddProperty(property)?;
        }
        // Cached properties only: the results hold no live reference to act on the application.
        cache.SetAutomationElementMode(AutomationElementMode_None)?;
        let found = automation
            .ElementFromHandle(HWND(hwnd as *mut _))?
            .FindAllBuildCache(
                TreeScope_Descendants,
                &automation.ControlViewCondition()?,
                &cache,
            )?;
        (0..found.Length()?)
            .map(|index| {
                let element = found.GetElement(index)?;
                let rect = element.CachedBoundingRectangle()?;
                Ok(UiElement {
                    control_type: element.CachedControlType()?.0,
                    name: element.CachedName()?.to_string(),
                    bounds: Rect {
                        x: rect.left,
                        y: rect.top,
                        width: rect.right.saturating_sub(rect.left),
                        height: rect.bottom.saturating_sub(rect.top),
                    },
                    enabled: element.CachedIsEnabled()?.as_bool(),
                    offscreen: element.CachedIsOffscreen()?.as_bool(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(width: u32, height: u32) -> ResolvedRect {
        ResolvedRect {
            x: -1080,
            y: 100,
            width,
            height,
            label: "app:1a".into(),
        }
    }

    /// Element whose bounds are relative to `window`.
    fn element(
        control_type: i32,
        name: &str,
        (x, y, width, height): (i32, i32, i32, i32),
    ) -> UiElement {
        UiElement {
            control_type,
            name: name.into(),
            bounds: Rect {
                x: x - 1080,
                y: y + 100,
                width,
                height,
            },
            enabled: true,
            offscreen: false,
        }
    }

    #[test]
    fn lists_only_usable_controls_with_click_coordinates() {
        let at = (100, 40, 60, 20);
        let mut disabled = element(50000, "Disabled", at);
        disabled.enabled = false;
        let mut offscreen = element(50000, "Offscreen", at);
        offscreen.offscreen = true;
        let elements = [
            element(50000, "Save", at),
            disabled,
            offscreen,
            element(50000, "Empty", (0, 0, 0, 0)),
            element(50000, "Left of it", (-80, 0, 100, 10)),
            element(50000, "Below it", (0, 1430, 100, 40)),
            element(50033, "Pane", at),
            element(50004, "", (0, 0, 2560, 1440)),
            element(50020, "Label", at),
            element(50020, " ", at),
        ];
        let rows = |width, height, all| -> Vec<_> {
            list(&elements, &window(width, height), None, all)
                .items
                .into_iter()
                .map(|i| (i.role, i.name, i.x, i.y))
                .collect()
        };
        // 2560x1440 is shown as 1280x720, so centers are halved.
        let save = ("button", "Save".to_string(), 65, 25);
        let edit = ("edit", String::new(), 640, 360);
        assert_eq!(rows(2560, 1440, false), [save.clone(), edit.clone()]);
        assert_eq!(
            rows(2560, 1440, true),
            [save, edit, ("text", "Label".into(), 65, 25)]
        );
        // A small window keeps native pixels.
        assert_eq!(rows(800, 600, false), [("button", "Save".into(), 130, 50)]);
    }

    #[test]
    fn find_matches_the_full_name_before_truncation_and_cap() {
        let at = (0, 0, 10, 10);
        let long = format!("{}|Ünique\nend", "é".repeat(80));
        let mut elements: Vec<_> = (0..130)
            .map(|i| element(50007, &format!("Item {i}"), at))
            .collect();
        elements.push(element(50000, &long, at));

        let listing = list(&elements, &window(800, 600), None, false);
        assert_eq!((listing.items.len(), listing.more), (100, 31));

        for needle in ["üNIQUE", "|ünique\nend", "/Ünique end"] {
            let listing = list(&elements, &window(800, 600), Some(needle), false);
            assert_eq!((listing.items.len(), listing.more), (1, 0), "{needle}");
            assert_eq!(listing.items[0].name, "é".repeat(60));
        }
        let none = list(&elements, &window(800, 600), Some("missing"), false);
        assert!(none.items.is_empty());
    }

    #[test]
    fn tail_keeps_the_last_rows_without_padding() {
        let raw = "one   \r\ntwo\ta\u{1b}   \r\n\r\nPS>   \r\n      \r\n\r\n";
        assert_eq!(tail(raw, 50), "one\ntwo a\n\nPS>");
        assert_eq!(tail(raw, 2), "\nPS>");
        assert_eq!(tail("  \n \n", 5), "");
        assert_eq!(tail("", 5), "");
    }

    #[cfg(windows)]
    #[test]
    fn a_hung_query_is_abandoned_on_deadline_or_cancellation() {
        use std::time::{Duration, Instant};
        let hang = || {
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        };
        let started = Instant::now();
        let cancel = CancelFlag::new();
        let error = with_deadline(Duration::from_millis(50), &cancel, hang).unwrap_err();
        assert!(error.contains("did not list its controls"), "{error}");
        cancel.cancel();
        let error = with_deadline(Duration::from_secs(30), &cancel, hang).unwrap_err();
        assert_eq!(error, "Operation cancelled");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            with_deadline(Duration::from_secs(5), &CancelFlag::new(), || Ok(7)),
            Ok(7)
        );
    }
}
