use serde::Serialize;

#[cfg(windows)]
use crate::{
    capture::CaptureMetadata,
    desktop::{MonitorList, WindowInfo},
};
use crate::{
    runner::{RunSummary, StepTrace},
    screenshots::{
        CleanReport, ConfigSource, DirUsage, EffectiveConfig, format_bytes, format_duration,
    },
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
window app_id op        | minimize|maximize|restore|resize WxH|snap <slot>|unsnap (slots: left right top-left top-right bottom-left bottom-right)
screenshot [id] [-o p]  | Save 1:1 PNG of window or --monitor (managed temp dir if -o omitted)
clean [flags]           | Clean KMM-managed screenshots (--all, --policy, --older-than, --keep, --max-size, --dry-run)
config [show|set|reset] | View or configure screenshot retention (max-age, max-files, max-size, dir)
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
                String::from("Id|Name|Position|Size|State")
            } else {
                String::from("Id|Monitor|Name|Position|Size|State")
            };
            for w in windows {
                let pos = format_app_position(w);
                if filtered_monitor.is_some() {
                    out.push_str(&format!(
                        "\n{}|{}|{}|{}x{}|{}",
                        w.id,
                        sanitize_cell(&w.name),
                        pos,
                        w.bounds.width,
                        w.bounds.height,
                        w.state
                    ));
                } else {
                    out.push_str(&format!(
                        "\n{}|{}|{}|{}|{}x{}|{}",
                        w.id,
                        w.monitor_id,
                        sanitize_cell(&w.name),
                        pos,
                        w.bounds.width,
                        w.bounds.height,
                        w.state
                    ));
                }
            }
            Ok(out)
        }
        OutputMode::Verbose => {
            let mut out = String::from(
                "Id|Monitor|Name|App|PID|Position|Virtual|Size|DPI|State|Minimized|Foreground",
            );
            for w in windows {
                let pos = format_app_position(w);
                out.push_str(&format!(
                    "\n{}|{}|{}|{}|{}|{}|{},{}|{}x{}|{}|{}|{}|{}",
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
                    w.state,
                    w.minimized,
                    w.foreground
                ));
            }
            Ok(out)
        }
    }
}

#[cfg(windows)]
#[derive(Serialize)]
struct ScreenshotJson<'a> {
    #[serde(flatten)]
    meta: &'a CaptureMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    pruned_files: Option<usize>,
}

#[cfg(windows)]
pub(crate) fn format_screenshot(
    meta: &CaptureMetadata,
    pruned_files: Option<usize>,
    mode: OutputMode,
) -> Result<String, String> {
    match mode {
        OutputMode::Json => {
            serde_json::to_string(&ScreenshotJson { meta, pruned_files }).map_err(|e| e.to_string())
        }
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
        OutputMode::Verbose => {
            let pruned_suffix = match pruned_files {
                Some(n) if n > 0 => format!(" pruned={n}"),
                _ => String::new(),
            };
            Ok(format!(
                "OK {} {}x{} target={} origin={},{} source={}x{} dpi={} scale={:.3}x{:.3}{pruned_suffix}",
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
            ))
        }
    }
}

pub(crate) fn format_clean(report: &CleanReport, mode: OutputMode) -> Result<String, String> {
    match mode {
        OutputMode::Json => serde_json::to_string(report).map_err(|e| e.to_string()),
        OutputMode::Compact => {
            let verb = if report.dry_run {
                "would clean"
            } else {
                "cleaned"
            };
            let noun = if report.removed_files == 1 {
                "file"
            } else {
                "files"
            };
            if report.removed_files == 0 {
                Ok(format!("OK {verb} 0 files"))
            } else {
                Ok(format!(
                    "OK {verb} {} {noun} ({})",
                    report.removed_files,
                    format_bytes(report.removed_bytes)
                ))
            }
        }
        OutputMode::Verbose => {
            let action = if report.dry_run {
                "would remove"
            } else {
                "removed"
            };
            let mut out = String::new();
            for entry in &report.files {
                out.push_str(&format!(
                    "{action} {} ({}, age={})\n",
                    entry.path,
                    format_bytes(entry.bytes),
                    format_duration(entry.age_secs)
                ));
            }
            let verb = if report.dry_run {
                "would clean"
            } else {
                "cleaned"
            };
            let noun = if report.removed_files == 1 {
                "file"
            } else {
                "files"
            };
            out.push_str(&format!(
                "OK {verb} {} {noun} ({}) remaining={} ({}) dir={}",
                report.removed_files,
                format_bytes(report.removed_bytes),
                report.remaining_files,
                format_bytes(report.remaining_bytes),
                report.dir
            ));
            Ok(out)
        }
    }
}

#[derive(Serialize)]
struct ConfigJson<'a> {
    config_path: String,
    config_exists: bool,
    dir: String,
    dir_source: ConfigSource,
    max_age_secs: Option<u64>,
    max_age: String,
    max_age_source: ConfigSource,
    max_files: Option<usize>,
    max_files_source: ConfigSource,
    max_bytes: Option<u64>,
    max_size: String,
    max_bytes_source: ConfigSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<&'a DirUsage>,
}

fn format_opt_age(secs: Option<u64>) -> String {
    secs.map_or_else(|| "off".into(), format_duration)
}

fn format_opt_files(count: Option<usize>) -> String {
    count.map_or_else(|| "off".into(), |n| n.to_string())
}

fn format_opt_size(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "off".into(), format_bytes)
}

fn config_to_json<'a>(cfg: &EffectiveConfig, usage: Option<&'a DirUsage>) -> ConfigJson<'a> {
    ConfigJson {
        config_path: cfg.config_path.display().to_string(),
        config_exists: cfg.config_exists,
        dir: cfg.dir.display().to_string(),
        dir_source: cfg.dir_source,
        max_age_secs: cfg.policy.max_age_secs,
        max_age: format_opt_age(cfg.policy.max_age_secs),
        max_age_source: cfg.max_age_source,
        max_files: cfg.policy.max_files,
        max_files_source: cfg.max_files_source,
        max_bytes: cfg.policy.max_bytes,
        max_size: format_opt_size(cfg.policy.max_bytes),
        max_bytes_source: cfg.max_bytes_source,
        usage,
    }
}

fn format_config_table(cfg: &EffectiveConfig) -> String {
    format!(
        "Key|Value|Source\ndir|{}|{}\nmax_age|{}|{}\nmax_files|{}|{}\nmax_size|{}|{}",
        sanitize_cell(&cfg.dir.display().to_string()),
        cfg.dir_source.as_str(),
        format_opt_age(cfg.policy.max_age_secs),
        cfg.max_age_source.as_str(),
        format_opt_files(cfg.policy.max_files),
        cfg.max_files_source.as_str(),
        format_opt_size(cfg.policy.max_bytes),
        cfg.max_bytes_source.as_str(),
    )
}

pub(crate) fn format_config_show(
    cfg: &EffectiveConfig,
    usage: &DirUsage,
    mode: OutputMode,
) -> Result<String, String> {
    match mode {
        OutputMode::Json => {
            serde_json::to_string(&config_to_json(cfg, Some(usage))).map_err(|e| e.to_string())
        }
        OutputMode::Compact => Ok(format_config_table(cfg)),
        OutputMode::Verbose => {
            let state = if cfg.config_exists {
                "saved"
            } else {
                "not created"
            };
            Ok(format!(
                "{}\nConfig: {} ({state})\nUsage: {} files ({})",
                format_config_table(cfg),
                cfg.config_path.display(),
                usage.files,
                format_bytes(usage.bytes)
            ))
        }
    }
}

pub(crate) fn format_config_updated(
    cfg: &EffectiveConfig,
    mode: OutputMode,
) -> Result<String, String> {
    let dir_part = if cfg.dir_source != ConfigSource::Default {
        format!(", dir={}", cfg.dir.display())
    } else {
        String::new()
    };
    let env_note = if cfg.has_env_override() {
        " [env override active]"
    } else {
        ""
    };
    let summary = format!(
        "OK config updated (max_age={}, max_files={}, max_size={}{dir_part}){env_note}",
        format_opt_age(cfg.policy.max_age_secs),
        format_opt_files(cfg.policy.max_files),
        format_opt_size(cfg.policy.max_bytes),
    );
    match mode {
        OutputMode::Json => {
            serde_json::to_string(&config_to_json(cfg, None)).map_err(|e| e.to_string())
        }
        OutputMode::Compact => Ok(summary),
        OutputMode::Verbose => Ok(format!(
            "{summary}\n{}\nConfig: {}",
            format_config_table(cfg),
            cfg.config_path.display()
        )),
    }
}

pub(crate) fn format_config_reset(
    cfg: &EffectiveConfig,
    mode: OutputMode,
) -> Result<String, String> {
    let summary = "OK config reset to defaults".to_string();
    match mode {
        OutputMode::Json => {
            serde_json::to_string(&config_to_json(cfg, None)).map_err(|e| e.to_string())
        }
        OutputMode::Compact => Ok(summary),
        OutputMode::Verbose => Ok(format!(
            "{summary}\n{}\nConfig: {}",
            format_config_table(cfg),
            cfg.config_path.display()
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
            state: crate::window_ops::WindowState::Minimized,
            foreground: false,
            single_monitor: false,
            on_primary: true,
        }];
        let compact = format_apps(&windows, Some(1), OutputMode::Compact).unwrap();
        assert!(compact.contains("309e4|Scratch|minimized|199x34|minimized"));
        assert!(!compact.contains("-32000"));
    }

    #[test]
    fn formats_clean_and_config_outputs_in_all_modes() {
        let report = CleanReport {
            dir: "/tmp/shots".into(),
            dry_run: true,
            removed_files: 1,
            removed_bytes: 2_048,
            remaining_files: 2,
            remaining_bytes: 4_096,
            files: vec![crate::screenshots::managed::CleanFileEntry {
                path: "/tmp/shots/kmm-1.png".into(),
                bytes: 2_048,
                age_secs: 120,
            }],
        };
        assert_eq!(
            format_clean(&report, OutputMode::Compact).unwrap(),
            "OK would clean 1 file (2KiB)"
        );
        let verbose = format_clean(&report, OutputMode::Verbose).unwrap();
        assert!(verbose.contains("would remove /tmp/shots/kmm-1.png (2KiB, age=2m)"));
        assert!(verbose.contains("remaining=2 (4KiB)"));
        let json = format_clean(&report, OutputMode::Json).unwrap();
        assert!(json.contains("\"dry_run\":true"));
        assert!(json.contains("\"removed_files\":1"));

        let cfg = EffectiveConfig {
            config_path: std::path::PathBuf::from("/tmp/config.json"),
            config_exists: true,
            dir: std::path::PathBuf::from("/custom/shots"),
            dir_source: ConfigSource::Config,
            policy: crate::screenshots::RetentionPolicy {
                max_age_secs: None,
                max_files: Some(10),
                max_bytes: Some(50_000_000),
            },
            max_age_source: ConfigSource::Config,
            max_files_source: ConfigSource::Env,
            max_bytes_source: ConfigSource::Config,
        };
        let usage = DirUsage {
            files: 3,
            bytes: 3_072,
        };
        let show_verbose = format_config_show(&cfg, &usage, OutputMode::Verbose).unwrap();
        assert!(show_verbose.contains("max_size|50MB|config"));
        assert!(show_verbose.contains("Usage: 3 files (3KiB)"));
        let updated = format_config_updated(&cfg, OutputMode::Compact).unwrap();
        assert!(updated.contains("dir=/custom/shots"));
        assert!(updated.contains("[env override active]"));
    }

    #[cfg(windows)]
    #[test]
    fn formats_screenshot_pruned_field_appropriately() {
        let meta = CaptureMetadata {
            target: "monitor:1".into(),
            output: "out.png".into(),
            captured_at_unix_ms: 1,
            desktop_x: 0,
            desktop_y: 0,
            crop: crate::capture::Region {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            source_width: 100,
            source_height: 100,
            width: 100,
            height: 100,
            dpi: 96,
            scale_x: 1.0,
            scale_y: 1.0,
        };
        assert!(
            !format_screenshot(&meta, None, OutputMode::Json)
                .unwrap()
                .contains("pruned_files")
        );
        assert!(
            !format_screenshot(&meta, Some(0), OutputMode::Verbose)
                .unwrap()
                .contains("pruned=")
        );
        assert!(
            format_screenshot(&meta, Some(3), OutputMode::Verbose)
                .unwrap()
                .contains("pruned=3")
        );
        assert!(
            format_screenshot(&meta, Some(3), OutputMode::Json)
                .unwrap()
                .contains("\"pruned_files\":3")
        );
    }
}
