use serde::Serialize;

use crate::runner::{RunSummary, StepTrace};
#[cfg(windows)]
use crate::{
    capture::CaptureMetadata,
    desktop::{MonitorList, WindowInfo},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputMode {
    Compact,
    Verbose,
    Json,
}

impl OutputMode {
    pub(crate) fn from_flags(verbose: bool, json: bool) -> Self {
        if json {
            Self::Json
        } else if verbose {
            Self::Verbose
        } else {
            Self::Compact
        }
    }
}

pub(crate) const ACTIONS_TABLE: &str = "\
Action                  | Description
move x,y                | Smooth curved move to (x, y)
click [x,y]             | Click at (x, y) or current cursor
double-click [x,y]      | Double-click at (x, y) or current cursor
move-click x,y          | Smooth move to (x, y), optional pause, click
hold ms [x,y]           | Hold mouse button for ms milliseconds
drag x1,y1 x2,y2        | Smooth drag from (x1, y1) to (x2, y2)
scroll-up steps         | Scroll up N wheel steps (1-100)
scroll-down steps       | Scroll down N wheel steps (1-100)
type text               | Type text (no control characters)
key combo               | Press key/shortcut (enter, tab, esc, ctrl+a)
wait ms                 | Pause for ms milliseconds
focus app_id            | Restore and focus window by hex id
screenshot [id] -o path | Save 1:1 PNG of window or --monitor
run file.json|-         | Run batch JSON from file or stdin

Targets (default: --monitor 1):
--monitor id            | Coords relative to monitor origin (0,0)
--app id                | Coords relative to window origin (0,0)
--abs                   | Raw virtual-desktop coords (may be negative)

Options:
--mode human|instant    | Execution mode on move/click/hold/drag/type/run (default: human; instant skips curves/typos, keeps delays)
--right / --middle      | Right or middle mouse button
--duration ms           | Curve duration (100-5000ms)
--delay ms              | Delay between actions / chars / move-click
--verbose / --json      | Detailed output or JSON format";

#[cfg_attr(not(windows), allow(dead_code))] // only the Windows `focus` output uses it
pub(crate) fn sanitize_cell(value: &str) -> String {
    value
        .replace('|', "/")
        .replace(['\r', '\n', '\t'], " ")
        .trim()
        .to_string()
}

#[cfg(windows)]
pub(crate) fn format_monitors(list: &MonitorList, mode: OutputMode) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(list).map_err(|e| e.to_string()),
        OutputMode::Compact => {
            let mut out = String::from("Id|Name|Resolution|Refresh Rate");
            for m in &list.monitors {
                let hz = if m.refresh_rate_hz > 0 {
                    format!("{}Hz", m.refresh_rate_hz)
                } else {
                    "?".into()
                };
                out.push_str(&format!(
                    "\n{}|{}|{}x{}|{}",
                    m.id,
                    sanitize_cell(&m.name),
                    m.bounds.width,
                    m.bounds.height,
                    hz
                ));
            }
            Ok(out)
        }
        OutputMode::Verbose => {
            let mut out =
                String::from("Id|Name|Resolution|Refresh Rate|Origin|Scale|Primary|Device");
            for m in &list.monitors {
                let hz = if m.refresh_rate_hz > 0 {
                    format!("{}Hz", m.refresh_rate_hz)
                } else {
                    "?".into()
                };
                out.push_str(&format!(
                    "\n{}|{}|{}x{}|{}|{},{}|{:.2}|{}|{}",
                    m.id,
                    sanitize_cell(&m.name),
                    m.bounds.width,
                    m.bounds.height,
                    hz,
                    m.bounds.x,
                    m.bounds.y,
                    m.scale,
                    m.primary,
                    sanitize_cell(&m.device)
                ));
            }
            Ok(out)
        }
    }
}

#[cfg(windows)]
fn format_app_position(w: &WindowInfo) -> String {
    if w.minimized {
        "minimized".into()
    } else {
        format!("{},{}", w.rel_x, w.rel_y)
    }
}

#[cfg(windows)]
pub(crate) fn format_apps(
    windows: &[WindowInfo],
    filtered_monitor: Option<u32>,
    mode: OutputMode,
) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(windows).map_err(|e| e.to_string()),
        OutputMode::Compact => {
            let mut out = if filtered_monitor.is_some() {
                String::from("Id|Name|Position|Size")
            } else {
                String::from("Id|Monitor|Name|Position|Size")
            };
            for w in windows {
                let pos = format_app_position(w);
                if filtered_monitor.is_some() {
                    out.push_str(&format!(
                        "\n{}|{}|{}|{}x{}",
                        w.id,
                        sanitize_cell(&w.name),
                        pos,
                        w.bounds.width,
                        w.bounds.height
                    ));
                } else {
                    out.push_str(&format!(
                        "\n{}|{}|{}|{}|{}x{}",
                        w.id,
                        w.monitor_id,
                        sanitize_cell(&w.name),
                        pos,
                        w.bounds.width,
                        w.bounds.height
                    ));
                }
            }
            Ok(out)
        }
        OutputMode::Verbose => {
            let mut out = String::from(
                "Id|Monitor|Name|App|PID|Position|Virtual|Size|DPI|Minimized|Foreground",
            );
            for w in windows {
                let pos = format_app_position(w);
                out.push_str(&format!(
                    "\n{}|{}|{}|{}|{}|{}|{},{}|{}x{}|{}|{}|{}",
                    w.id,
                    w.monitor_id,
                    sanitize_cell(&w.name),
                    sanitize_cell(&w.application),
                    w.pid,
                    pos,
                    w.bounds.x,
                    w.bounds.y,
                    w.bounds.width,
                    w.bounds.height,
                    w.dpi,
                    w.minimized,
                    w.foreground
                ));
            }
            Ok(out)
        }
    }
}

#[cfg(windows)]
pub(crate) fn format_screenshot(
    meta: &CaptureMetadata,
    mode: OutputMode,
) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(meta).map_err(|e| e.to_string()),
        OutputMode::Compact => {
            let scaled = (meta.scale_x - 1.0).abs() > 1e-6 || (meta.scale_y - 1.0).abs() > 1e-6;
            if scaled {
                Ok(format!(
                    "OK {} {}x{} (scale {:.2}x{:.2})",
                    meta.output, meta.width, meta.height, meta.scale_x, meta.scale_y
                ))
            } else {
                Ok(format!("OK {} {}x{}", meta.output, meta.width, meta.height))
            }
        }
        OutputMode::Verbose => Ok(format!(
            "OK {} {}x{} target={} origin={},{} source={}x{} dpi={} scale={:.3}x{:.3}",
            meta.output,
            meta.width,
            meta.height,
            meta.target,
            meta.desktop_x,
            meta.desktop_y,
            meta.source_width,
            meta.source_height,
            meta.dpi,
            meta.scale_x,
            meta.scale_y
        )),
    }
}

#[derive(Serialize)]
struct CursorOutput {
    x: i32,
    y: i32,
    virtual_x: i32,
    virtual_y: i32,
    target: String,
}

pub(crate) fn format_cursor(
    x: i32,
    y: i32,
    virtual_x: i32,
    virtual_y: i32,
    target: &str,
    mode: OutputMode,
) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(&CursorOutput {
            x,
            y,
            virtual_x,
            virtual_y,
            target: target.to_string(),
        })
        .map_err(|e| e.to_string()),
        OutputMode::Compact => Ok(format!("{x},{y}")),
        OutputMode::Verbose => Ok(format!(
            "{x},{y} (virtual={virtual_x},{virtual_y} target={target})"
        )),
    }
}

pub(crate) fn format_step(trace: &StepTrace, mode: OutputMode) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(trace).map_err(|e| e.to_string()),
        OutputMode::Compact => Ok(trace.compact.clone()),
        OutputMode::Verbose => Ok(format!(
            "{} [{} {}ms]",
            trace.verbose, trace.action, trace.elapsed_ms
        )),
    }
}

pub(crate) fn format_run(summary: &RunSummary, mode: OutputMode) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(summary).map_err(|e| e.to_string()),
        OutputMode::Compact => Ok(format!(
            "OK {}/{} actions",
            summary.completed, summary.total
        )),
        OutputMode::Verbose => {
            let mut out = String::new();
            for (idx, step) in summary.steps.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "step {}/{}: {} ({}ms)",
                    idx + 1,
                    summary.total,
                    step.verbose,
                    step.elapsed_ms
                ));
            }
            out.push_str(&format!(
                "\nOK {}/{} actions ({}ms)",
                summary.completed, summary.total, summary.elapsed_ms
            ));
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_table_cells() {
        assert_eq!(sanitize_cell("A | B\nC\tD"), "A / B C D");
    }

    #[test]
    fn formats_cursor_in_all_modes() {
        assert_eq!(
            format_cursor(10, 20, -1070, 20, "monitor:2", OutputMode::Compact).unwrap(),
            "10,20"
        );
        assert!(
            format_cursor(10, 20, -1070, 20, "monitor:2", OutputMode::Verbose)
                .unwrap()
                .contains("virtual=-1070,20")
        );
        assert!(
            format_cursor(10, 20, -1070, 20, "monitor:2", OutputMode::Json)
                .unwrap()
                .contains("\"virtual_x\":-1070")
        );
    }

    #[cfg(windows)]
    #[test]
    fn formats_minimized_apps_without_raw_sentinel_coordinates() {
        let windows = vec![WindowInfo {
            id: "309e4".into(),
            name: "Scratch".into(),
            title: "Scratch".into(),
            application: "scratch.exe".into(),
            pid: 99,
            monitor_id: 1,
            monitor_device: "DISPLAY1".into(),
            bounds: crate::desktop::DesktopBounds {
                x: -32000,
                y: -32000,
                width: 199,
                height: 34,
            },
            rel_x: -32000,
            rel_y: -32000,
            dpi: 96,
            minimized: true,
            foreground: false,
            single_monitor: false,
            on_primary: true,
        }];
        let compact = format_apps(&windows, Some(1), OutputMode::Compact).unwrap();
        assert!(compact.contains("309e4|Scratch|minimized|199x34"));
        assert!(!compact.contains("-32000"));
    }
}
