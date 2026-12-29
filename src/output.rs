use serde::Serialize;

#[cfg(windows)]
use crate::{
    capture::CaptureMetadata,
    desktop::{MonitorList, WindowInfo},
};
use crate::{
    runner::{NOT_FOREGROUND, RunSummary, StepTrace},
    screenshots::{
        CleanReport, ConfigSource, DirUsage, EffectiveConfig, format_bytes, format_duration,
    },
    ui::UiListing,
    view::CoordMap,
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

/// Keeps untrusted text on one row and in one column: no separators, control characters, Unicode
/// line breaks, or bidirectional overrides.
pub(crate) fn sanitize_cell(value: &str) -> String {
    value
        .replace('|', "/")
        .replace(
            |c: char| {
                c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            },
            " ",
        )
        .trim()
        .to_string()
}

/// The `--find` rule: `name` contains `text`, ignoring case. Both are sanitized like table cells,
/// so text copied from a listing matches.
pub(crate) fn name_contains(name: &str, text: &str) -> bool {
    sanitize_cell(name)
        .to_lowercase()
        .contains(&sanitize_cell(text).to_lowercase())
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
                String::from("Id|Name|Position(px)|Size(px)|State")
            } else {
                String::from("Id|Monitor|Name|Position(px)|Size(px)|State")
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

/// `<path> WxH`, plus the target and `--map` flags to copy when the image is not the default
/// screenshot. `target` is a resolved `app:<id>` or `monitor:<id>` label.
pub(crate) fn screenshot_line(
    output: &str,
    width: u32,
    height: u32,
    target: &str,
    map: Option<CoordMap>,
) -> String {
    let map = map.map_or_else(String::new, |m| {
        format!(" --{} --map {m}", target.replacen(':', " ", 1))
    });
    format!("{output} {width}x{height}{map}")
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
    let line = screenshot_line(
        &meta.output,
        meta.width,
        meta.height,
        &meta.target,
        meta.map,
    );
    match mode {
        OutputMode::Json => {
            serde_json::to_string(&ScreenshotJson { meta, pruned_files }).map_err(|e| e.to_string())
        }
        OutputMode::Compact => Ok(format!("OK {line}")),
        OutputMode::Verbose => {
            let pruned_suffix = match pruned_files {
                Some(n) if n > 0 => format!(" pruned={n}"),
                _ => String::new(),
            };
            Ok(format!(
                "OK {line} target={} origin={},{} source={}x{} dpi={} scale={:.3}x{:.3}{pruned_suffix}",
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

/// Terminal text as read; split panes are told apart by a header line.
pub(crate) fn text_block(panes: &[String]) -> String {
    if let [only] = panes {
        return only.clone();
    }
    let total = panes.len();
    panes
        .iter()
        .enumerate()
        .map(|(idx, pane)| format!("--- pane {}/{total} ---\n{pane}", idx + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `Role|Name|At` rows; `At` is ready to pass to a click on the same window.
pub(crate) fn ui_table(listing: &UiListing) -> String {
    let mut out = String::from("Role|Name|At");
    for item in &listing.items {
        out.push_str(&format!(
            "\n{}|{}|{},{}",
            item.role, item.name, item.x, item.y
        ));
    }
    if listing.more > 0 {
        out.push_str(&format!("\n... {} more, use --find", listing.more));
    }
    out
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

/// Formats a finished or failed batch. Compact mode keeps only the steps an agent must read:
/// screenshots, `ui` listings, terminal text, and windows left without the foreground. A failed one
/// (`completed < total`) gets no `OK` line.
pub(crate) fn format_run(summary: &RunSummary, mode: OutputMode) -> Result<String, String> {
    let (completed, total) = (summary.completed, summary.total);
    let (mut lines, ok_line): (Vec<String>, String) = match mode {
        OutputMode::Json => return serde_json::to_string(summary).map_err(|e| e.to_string()),
        OutputMode::Compact => (
            summary
                .steps
                .iter()
                .filter(|step| {
                    matches!(step.action.as_str(), "screenshot" | "ui" | "text")
                        || step.compact.ends_with(NOT_FOREGROUND)
                })
                .map(|step| step.compact.clone())
                .collect(),
            format!("OK {completed}/{total} actions"),
        ),
        OutputMode::Verbose => (
            summary
                .steps
                .iter()
                .enumerate()
                .map(|(idx, step)| {
                    format!(
                        "step {}/{total}: {} ({}ms)",
                        idx + 1,
                        step.verbose,
                        step.elapsed_ms
                    )
                })
                .collect(),
            format!("OK {completed}/{total} actions ({}ms)", summary.elapsed_ms),
        ),
    };
    if completed == total {
        lines.push(ok_line);
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_table_cells() {
        assert_eq!(sanitize_cell("A | B\nC\tD\u{1b}E"), "A / B C D E");
        assert_eq!(sanitize_cell("A\u{2028}B\u{202e}C\u{2066}D"), "A B C D");
    }

    #[test]
    fn name_search_ignores_case_but_not_accents() {
        for (name, text) in [
            ("Notepad - Save As", "save as"),
            ("Relatório de AÇÃO", "ação"),
            ("relatório de ação", "AÇÃO"),
            ("Édition", "é"),
            ("Inbox | Mail", "inbox | mail"),
            ("Inbox | Mail", "inbox / mail"),
            ("anything", "  "),
        ] {
            assert!(name_contains(name, text), "{name:?} {text:?}");
        }
        for (name, text) in [("Notepad", "Save"), ("é", "e"), ("e", "é")] {
            assert!(!name_contains(name, text), "{name:?} {text:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn no_apps_prints_only_the_header_or_an_empty_array() {
        assert_eq!(
            format_apps(&[], None, OutputMode::Compact).unwrap(),
            "Id|Monitor|Name|Position(px)|Size(px)|State"
        );
        assert_eq!(
            format_apps(&[], Some(1), OutputMode::Compact).unwrap(),
            "Id|Name|Position(px)|Size(px)|State"
        );
        assert_eq!(format_apps(&[], None, OutputMode::Json).unwrap(), "[]");
    }

    #[test]
    fn split_panes_get_headers_and_one_pane_does_not() {
        assert_eq!(text_block(&["a\nb".into()]), "a\nb");
        assert_eq!(
            text_block(&["a".into(), "b".into()]),
            "--- pane 1/2 ---\na\n--- pane 2/2 ---\nb"
        );
    }

    #[test]
    fn run_output_keeps_screenshots_and_warnings_and_marks_only_full_runs_ok() {
        let step = |action: &str, compact: &str| StepTrace {
            action: action.into(),
            compact: compact.into(),
            verbose: format!("{action} details"),
            elapsed_ms: 1,
        };
        let mut summary = RunSummary {
            completed: 3,
            total: 3,
            elapsed_ms: 9,
            steps: vec![
                step("screenshot", "OK a.png 10x10"),
                step("click", "OK clicked 1,2"),
                step("screenshot", "OK b.png 20x20"),
            ],
        };
        assert_eq!(
            format_run(&summary, OutputMode::Compact).unwrap(),
            "OK a.png 10x10\nOK b.png 20x20\nOK 3/3 actions"
        );
        assert_eq!(
            format_run(&summary, OutputMode::Verbose).unwrap(),
            "step 1/3: screenshot details (1ms)\nstep 2/3: click details (1ms)\n\
             step 3/3: screenshot details (1ms)\nOK 3/3 actions (9ms)"
        );
        let json = format_run(&summary, OutputMode::Json).unwrap();
        assert!(json.contains("OK a.png 10x10") && !json.contains("verbose"));

        summary.total = 4;
        assert_eq!(
            format_run(&summary, OutputMode::Compact).unwrap(),
            "OK a.png 10x10\nOK b.png 20x20"
        );
        assert!(
            format_run(&summary, OutputMode::Verbose)
                .unwrap()
                .ends_with("step 3/4: screenshot details (1ms)")
        );

        let warning = format!("OK window 1a left{NOT_FOREGROUND}");
        summary.steps[0] = step("window", "OK window 1a left");
        summary.steps[1] = step("window", &warning);
        assert_eq!(
            format_run(&summary, OutputMode::Compact).unwrap(),
            format!("{warning}\nOK b.png 20x20")
        );

        let table = "Role|Name|At\nbutton|Save|1,2";
        summary.steps.push(step("ui", table));
        summary.steps.push(step("click", "OK clicked 1,2"));
        assert_eq!(
            format_run(&summary, OutputMode::Compact).unwrap(),
            format!("{warning}\nOK b.png 20x20\n{table}")
        );
    }

    #[test]
    fn ui_table_lists_rows_and_reports_hidden_ones() {
        let mut listing = UiListing {
            items: vec![crate::ui::UiItem {
                role: "button",
                name: "Save".into(),
                x: 612,
                y: 344,
            }],
            more: 0,
        };
        assert_eq!(ui_table(&listing), "Role|Name|At\nbutton|Save|612,344");
        listing.more = 12;
        assert!(ui_table(&listing).ends_with("612,344\n... 12 more, use --find"));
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
        assert!(compact.starts_with("Id|Name|Position(px)|Size(px)|State\n"));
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
        let mut meta = CaptureMetadata {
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
            map: None,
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
        assert_eq!(
            format_screenshot(&meta, None, OutputMode::Compact).unwrap(),
            "OK out.png 100x100"
        );
        meta.map = Some("100x100:100x100+40,20".parse().unwrap());
        for (mode, expected) in [
            (
                OutputMode::Compact,
                "OK out.png 100x100 --monitor 1 --map 100x100:100x100+40,20",
            ),
            (
                OutputMode::Verbose,
                " --monitor 1 --map 100x100:100x100+40,20 target=",
            ),
            (OutputMode::Json, "\"map\":\"100x100:100x100+40,20\""),
        ] {
            let text = format_screenshot(&meta, None, mode).unwrap();
            assert!(text.contains(expected), "{text}");
        }
    }
}
