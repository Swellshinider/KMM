use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand};

use crate::{
    runner::Target,
    schema::{
        CropSpec, DEFAULT_TEXT_LINES, ExecutionMode, MAX_TEXT_LINES, MAX_WINDOW_EDGE_PX,
        MouseButton, normalize_app_id,
    },
    screenshots::{
        DirSetting, LimitSetting, parse_dir_setting, parse_duration_secs, parse_max_age_setting,
        parse_max_files_setting, parse_max_size_setting, parse_size_bytes,
    },
    view::CoordMap,
    window_ops::{SnapSlot, WindowOp},
};

#[derive(Debug, Parser)]
#[command(
    name = "kmm",
    version,
    about = "Standalone CLI for smooth local desktop automation",
    disable_help_subcommand = false,
    after_help = ROOT_HELP
)]
pub(crate) struct Cli {
    /// Detailed output for debugging
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// Machine-readable JSON output
    #[arg(long, global = true, conflicts_with = "verbose")]
    pub json: bool,

    /// Run inside an elevated session (id from 'kmm session start'; or set KMM_SESSION)
    #[arg(long, global = true, value_name = "ID")]
    pub session: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, Args)]
pub(crate) struct ModeArgs {
    /// Execution mode: 'instant' (default) or 'human' (curved mouse, natural typing with typos)
    #[arg(long, value_enum)]
    pub mode: Option<ExecutionMode>,
}

#[derive(Debug, Clone, Copy, Args)]
pub(crate) struct MapArgs {
    /// Coordinates are pixels of a cropped or resized screenshot (copy the target and map flags it printed)
    #[arg(long, value_name = "SWxSH:IWxIH+X,Y", conflicts_with = "abs")]
    pub map: Option<CoordMap>,
}

#[derive(Debug, Clone, Args)]
pub(crate) struct TargetArgs {
    /// Coordinates relative to monitor ID (default: 1)
    #[arg(long, value_parser = parse_positive_u32, conflicts_with_all = ["app", "abs"])]
    pub monitor: Option<u32>,

    /// Coordinates relative to window hex ID (from 'kmm apps')
    #[arg(long, value_parser = normalize_app_id, conflicts_with_all = ["monitor", "abs"])]
    pub app: Option<String>,

    /// Raw virtual-desktop coordinates (may be negative)
    #[arg(long, conflicts_with_all = ["monitor", "app"])]
    pub abs: bool,
}

impl TargetArgs {
    pub(crate) fn into_target(self) -> Target {
        if self.abs {
            Target::Abs
        } else if let Some(app) = self.app {
            Target::App(app)
        } else if let Some(monitor) = self.monitor {
            Target::Monitor(monitor)
        } else {
            Target::DefaultPrimary
        }
    }
}

#[derive(Debug, Clone, Copy, Args)]
pub(crate) struct ButtonArgs {
    /// Use right mouse button
    #[arg(long, conflicts_with = "middle")]
    pub right: bool,

    /// Use middle mouse button
    #[arg(long, conflicts_with = "right")]
    pub middle: bool,
}

impl ButtonArgs {
    pub(crate) fn button(self) -> MouseButton {
        if self.right {
            MouseButton::Right
        } else if self.middle {
            MouseButton::Middle
        } else {
            MouseButton::Left
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub(crate) fn as_array(self) -> [i32; 2] {
        [self.x, self.y]
    }
}

pub(crate) fn parse_point(raw: &str) -> Result<Point, String> {
    let (xs, ys) = raw
        .split_once(',')
        .ok_or_else(|| format!("Invalid coordinates '{raw}': expected x,y (e.g. 123,456)"))?;
    if ys.contains(',') {
        return Err(format!(
            "Invalid coordinates '{raw}': expected x,y (e.g. 123,456)"
        ));
    }
    let x = xs
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("Invalid x coordinate in '{raw}'"))?;
    let y = ys
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("Invalid y coordinate in '{raw}'"))?;
    Ok(Point { x, y })
}

pub(crate) fn parse_crop(raw: &str) -> Result<CropSpec, String> {
    let parts: Vec<&str> = raw.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("Invalid crop '{raw}': expected x,y,width,height"));
    }
    let parse_u32 = |s: &str, name: &str| {
        s.trim()
            .parse::<u32>()
            .map_err(|_| format!("Invalid crop {name} in '{raw}'"))
    };
    let x = parse_u32(parts[0], "x")?;
    let y = parse_u32(parts[1], "y")?;
    let width = parse_u32(parts[2], "width")?;
    let height = parse_u32(parts[3], "height")?;
    if width == 0 || height == 0 {
        return Err("Crop width and height must be > 0".into());
    }
    Ok(CropSpec {
        x,
        y,
        width,
        height,
    })
}

pub(crate) fn parse_window_size(raw: &str) -> Result<[u32; 2], String> {
    let invalid = || format!("Invalid size '{raw}': expected WIDTHxHEIGHT (e.g. 800x600)");
    let (w, h) = raw.split_once(['x', 'X']).ok_or_else(invalid)?;
    let edge = |s: &str| {
        let s = s.trim();
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<u32>().ok())
            .flatten()
            .filter(|v| (1..=MAX_WINDOW_EDGE_PX).contains(v))
            .ok_or_else(invalid)
    };
    Ok([edge(w)?, edge(h)?])
}

fn parse_positive_u32(raw: &str) -> Result<u32, String> {
    let value = raw
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("Invalid number '{raw}'"))?;
    if value == 0 {
        return Err("Value must be >= 1".into());
    }
    Ok(value)
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// List connected monitors
    Monitors,

    /// List visible windows (optionally filtered by monitor ID or name)
    #[command(alias = "windows")]
    Apps {
        /// Optional monitor ID (from 'kmm monitors')
        #[arg(value_parser = parse_positive_u32)]
        monitor_id: Option<u32>,

        /// Only windows whose name contains this text (ignores case)
        #[arg(long)]
        find: Option<String>,
    },

    /// Focus (and restore if minimized) a window by hex ID
    Focus {
        /// Window hex ID (from 'kmm apps')
        #[arg(value_parser = normalize_app_id)]
        app_id: String,
    },

    /// Minimize, maximize, restore, resize, snap, unsnap, or close a window by hex ID
    Window {
        /// Window hex ID (from 'kmm apps')
        #[arg(value_parser = normalize_app_id)]
        app_id: String,

        #[command(subcommand)]
        op: WindowCommand,
    },

    /// Start or stop a session that runs commands with administrator rights
    Session {
        #[command(subcommand)]
        action: SessionCommand,
    },

    /// Capture a PNG screenshot of a window or monitor (reduced to at most 1280 px)
    Screenshot {
        /// Window hex ID to capture (omit when using --monitor)
        #[arg(value_parser = normalize_app_id, conflicts_with = "monitor")]
        app_id: Option<String>,

        /// Monitor ID to capture instead of a window
        #[arg(long, value_parser = parse_positive_u32, conflicts_with = "app_id")]
        monitor: Option<u32>,

        /// Output PNG file path (omit to save in KMM's managed screenshot directory)
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Crop x,y,width,height in default-screenshot pixels (saved in native detail when it fits)
        #[arg(long, value_parser = parse_crop)]
        crop: Option<CropSpec>,

        /// Maximum edge in pixels, replacing the default limit
        #[arg(long, value_parser = parse_positive_u32, conflicts_with = "full")]
        max_size: Option<u32>,

        /// Save 1:1 native pixels (to keep or inspect; use --crop for precise clicks)
        #[arg(long)]
        full: bool,

        /// Skip opportunistic auto-prune when saving to the managed directory
        #[arg(long, conflicts_with = "output")]
        no_cleanup: bool,
    },

    /// List a window's controls as text, with the coordinates to click (cheaper than a screenshot)
    Ui {
        /// Window hex ID (from 'kmm apps')
        #[arg(value_parser = normalize_app_id)]
        app_id: String,

        /// Only controls whose name contains this text (ignores case)
        #[arg(long)]
        find: Option<String>,

        /// Also list plain text
        #[arg(long)]
        all: bool,
    },

    /// Print the last lines of a terminal window (Windows Terminal or classic console)
    Text {
        /// Window hex ID (from 'kmm apps')
        #[arg(value_parser = normalize_app_id)]
        app_id: String,

        /// Lines to print from the end of each pane (1-1000)
        #[arg(long, default_value_t = DEFAULT_TEXT_LINES,
            value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_TEXT_LINES)))]
        lines: u32,
    },

    /// Clean KMM-managed screenshots (default: remove all managed screenshots)
    Clean {
        /// Remove all KMM-managed screenshots (default when no filter flags are given)
        #[arg(long, conflicts_with_all = ["policy", "older_than", "keep", "max_size"])]
        all: bool,

        /// Apply the configured retention policy without capturing a screenshot
        #[arg(long, conflicts_with_all = ["all", "older_than", "keep", "max_size"])]
        policy: bool,

        /// Remove managed screenshots older than duration (e.g. 30m, 24h, 7d)
        #[arg(long, value_parser = parse_duration_secs)]
        older_than: Option<u64>,

        /// Keep at most N newest managed screenshots
        #[arg(long)]
        keep: Option<usize>,

        /// Keep total managed screenshot size at or below limit (e.g. 50MB, 200MiB)
        #[arg(long, value_parser = parse_size_bytes)]
        max_size: Option<u64>,

        /// Preview what would be deleted without removing files
        #[arg(long)]
        dry_run: bool,
    },

    /// View or configure KMM screenshot retention settings
    Config {
        #[command(subcommand)]
        action: Option<ConfigCommand>,
    },

    /// Print cursor coordinates in the same space clicks use
    Cursor {
        #[command(flatten)]
        target: TargetArgs,
    },

    /// Move the mouse to x,y
    Move {
        /// Target coordinates x,y
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Point,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        map: MapArgs,

        /// Curved movement duration in ms (100-5000; human mode only)
        #[arg(long)]
        duration: Option<u64>,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Click at x,y (or at current cursor position)
    Click {
        /// Optional coordinates x,y
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Option<Point>,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        map: MapArgs,

        #[command(flatten)]
        button: ButtonArgs,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Double-click at x,y (or at current cursor position)
    DoubleClick {
        /// Optional coordinates x,y
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Option<Point>,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        map: MapArgs,

        #[command(flatten)]
        button: ButtonArgs,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Move to x,y and click
    MoveClick {
        /// Target coordinates x,y
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Point,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        map: MapArgs,

        #[command(flatten)]
        button: ButtonArgs,

        /// Curved movement duration in ms (100-5000; human mode only)
        #[arg(long)]
        duration: Option<u64>,

        /// Pause in ms between move arrival and click
        #[arg(long)]
        delay: Option<u64>,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Press and hold mouse button for N milliseconds
    Hold {
        /// Hold duration in ms (1-30000)
        ms: u64,

        /// Optional coordinates x,y to move to before holding
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Option<Point>,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        map: MapArgs,

        #[command(flatten)]
        button: ButtonArgs,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Drag from x1,y1 to x2,y2
    Drag {
        /// Start coordinates x1,y1
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        from: Point,

        /// End coordinates x2,y2
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        to: Point,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        map: MapArgs,

        #[command(flatten)]
        button: ButtonArgs,

        /// Drag movement duration in ms (100-5000; human mode only)
        #[arg(long)]
        duration: Option<u64>,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Scroll up by N wheel steps (1-100)
    ScrollUp {
        /// Number of wheel steps (1-100)
        #[arg(value_parser = parse_positive_u32)]
        steps: u32,
    },

    /// Scroll down by N wheel steps (1-100)
    ScrollDown {
        /// Number of wheel steps (1-100)
        #[arg(value_parser = parse_positive_u32)]
        steps: u32,
    },

    /// Type text (no control characters)
    Type {
        /// Text to type
        text: String,

        /// Delay in ms between characters (human: base cadence with jitter, default ~75ms; instant: fixed, default 0)
        #[arg(long)]
        delay: Option<u64>,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Send a key or shortcut combo (e.g. enter, tab, ctrl+a, ctrl+shift+t)
    Key {
        /// Key or combo name
        combo: String,
    },

    /// Pause for N milliseconds
    Wait {
        /// Duration in ms
        ms: u64,
    },

    /// Execute a batch JSON automation file (or '-' for stdin)
    #[command(
        alias = "execute",
        after_help = RUN_JSON_HELP
    )]
    Run {
        /// Path to JSON file, or '-' to read from stdin
        file: String,

        #[command(flatten)]
        target: TargetArgs,

        /// Default delay in ms between actions
        #[arg(long)]
        delay: Option<u64>,

        #[command(flatten)]
        mode: ModeArgs,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SessionCommand {
    /// Ask for administrator approval once (UAC) and print the session id
    Start {
        /// Start the helper without elevation (tests)
        #[arg(long, hide = true)]
        no_elevate: bool,
    },

    /// End the session given by --session or KMM_SESSION
    Stop,

    /// The elevated helper itself; started by 'session start'
    #[command(hide = true)]
    Serve {
        tag: String,
        client_pid: u32,
        sid: String,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum WindowCommand {
    /// Minimize the window
    Minimize,

    /// Maximize the window
    Maximize,

    /// Restore a minimized or maximized window
    Restore,

    /// Resize the visible frame in physical pixels (e.g. 800x600)
    Resize {
        #[arg(value_parser = parse_window_size)]
        size: [u32; 2],
    },

    /// Dock the window to a half or quarter of its monitor (Win+Arrow)
    Snap {
        #[arg(value_enum)]
        slot: SnapSlot,
    },

    /// Undock a snapped (or maximized) window back to its previous size
    Unsnap,

    /// Ask the window to close, like clicking its X (never forces it)
    Close,
}

impl WindowCommand {
    pub(crate) fn parts(&self) -> (WindowOp, Option<[u32; 2]>, Option<SnapSlot>) {
        match self {
            Self::Minimize => (WindowOp::Minimize, None, None),
            Self::Maximize => (WindowOp::Maximize, None, None),
            Self::Restore => (WindowOp::Restore, None, None),
            Self::Resize { size } => (WindowOp::Resize, Some(*size), None),
            Self::Snap { slot } => (WindowOp::Snap, None, Some(*slot)),
            Self::Unsnap => (WindowOp::Unsnap, None, None),
            Self::Close => (WindowOp::Close, None, None),
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// Show effective screenshot retention settings and sources
    Show,

    /// Persist screenshot retention settings (use 'off' to disable a limit)
    #[command(group = ArgGroup::new("setting").required(true).multiple(true))]
    Set {
        /// Maximum screenshot age before auto-prune (e.g. 30m, 24h, 7d, or 'off')
        #[arg(long, group = "setting", value_parser = parse_max_age_setting)]
        max_age: Option<LimitSetting<u64>>,

        /// Maximum number of managed screenshots to keep (e.g. 50, or 'off')
        #[arg(long, group = "setting", value_parser = parse_max_files_setting)]
        max_files: Option<LimitSetting<usize>>,

        /// Maximum total size of managed screenshots (e.g. 200MiB, 1GB, or 'off')
        #[arg(long, group = "setting", value_parser = parse_max_size_setting)]
        max_size: Option<LimitSetting<u64>>,

        /// Managed screenshot directory path, or 'default'
        #[arg(long, group = "setting", value_parser = parse_dir_setting)]
        dir: Option<DirSetting>,
    },

    /// Reset saved configuration to built-in defaults
    Reset,
}

impl Command {
    /// `--mode` given on the command line, for the commands that accept it.
    pub(crate) fn cli_mode(&self) -> Option<ExecutionMode> {
        match self {
            Self::Move { mode, .. }
            | Self::Click { mode, .. }
            | Self::DoubleClick { mode, .. }
            | Self::MoveClick { mode, .. }
            | Self::Hold { mode, .. }
            | Self::Drag { mode, .. }
            | Self::Type { mode, .. }
            | Self::Run { mode, .. } => mode.mode,
            _ => None,
        }
    }

    /// `--map` given on the command line, for the commands that take coordinates.
    pub(crate) fn cli_map(&self) -> Option<CoordMap> {
        match self {
            Self::Move { map, .. }
            | Self::Click { map, .. }
            | Self::DoubleClick { map, .. }
            | Self::MoveClick { map, .. }
            | Self::Hold { map, .. }
            | Self::Drag { map, .. } => map.map,
            _ => None,
        }
    }
}

const ROOT_HELP: &str = "\
Coordinates are pixels of the target's default screenshot; if a screenshot line ends with --app/--monitor and --map, pass those flags with them.
To find a window's id by part of its title, use 'kmm apps --find <text>'.
To find a control, try 'kmm ui <app_id> --find <text>' first: it prints Role|Name|At, and At works in 'kmm click <At> --app <app_id>'. If nothing useful is listed, take a screenshot.
Batch multi-step work in one call with 'kmm run -' (JSON on stdin; see 'kmm run --help').
To read a terminal's output use 'kmm text <app_id>'. Administrator windows need a session: 'kmm session start' (one UAC prompt), then add --session <id> to each command.";

const RUN_JSON_HELP: &str = "\
JSON schema example:
  {\"delay_ms\":100,\"automations\":[{\"app\":\"1a04f2\",\"actions\":[
    {\"type\":\"focus\",\"value\":\"1a04f2\"},
    {\"type\":\"window\",\"value\":\"1a04f2\",\"op\":\"snap\",\"slot\":\"left\"},
    {\"type\":\"move-click\",\"value\":[123,456],\"button\":\"left\"},
    {\"type\":\"type\",\"value\":\"Hello!\"},
    {\"type\":\"key\",\"value\":\"enter\"},
    {\"type\":\"wait\",\"value\":250},
    {\"type\":\"scroll-down\",\"value\":3},
    {\"type\":\"hold\",\"value\":500,\"button\":\"right\"},
    {\"type\":\"drag\",\"from\":[10,20],\"to\":[300,400]},
    {\"type\":\"ui\",\"value\":\"1a04f2\",\"find\":\"Save\"},
    {\"type\":\"screenshot\",\"output\":\"out.png\"}
  ]}]}

Modes (on file, block, or action): \"mode\":\"instant\" (default) | \"mode\":\"human\"
Targets (on block or action): \"monitor\":1 | \"app\":\"<hex>\" | \"abs\":true
Coordinates: pixels of the target's default screenshot; for a cropped or resized one, set its printed target and map on the block: \"app\":\"1a04f2\",\"map\":\"800x600:800x600+400,200\"
Screenshot: omit \"output\" to save in KMM's managed directory with auto-prune; options \"crop\":{\"x\":0,\"y\":0,\"width\":400,\"height\":300}, \"max_size\":800, \"full\":true
Window ops: minimize, maximize, restore, resize (\"size\":[w,h]), snap (\"slot\":left|right|top-left|top-right|bottom-left|bottom-right), unsnap, close
Action types: focus, window, move, click, double-click, move-click, hold, drag, scroll-up, scroll-down, type, key, wait, screenshot, ui (lists controls; optional \"find\", \"all\":true), text (terminal output; optional \"lines\")";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        let mut full = vec!["kmm"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full)
    }

    #[test]
    fn parses_window_subcommands() {
        let window = |args: &[&str]| match parse(args).unwrap().command {
            Command::Window { app_id, op } => (app_id, op.parts()),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(
            window(&["window", "0x1A", "minimize"]),
            ("1a".into(), (WindowOp::Minimize, None, None))
        );
        assert_eq!(
            window(&["window", "1a", "resize", "800X600"]).1,
            (WindowOp::Resize, Some([800, 600]), None)
        );
        assert_eq!(
            window(&["window", "1a", "snap", "top-left"]).1,
            (WindowOp::Snap, None, Some(SnapSlot::TopLeft))
        );
        assert_eq!(
            window(&["window", "0x1A", "close"]),
            ("1a".into(), (WindowOp::Close, None, None))
        );
        for bad in [
            &["window", "1a", "close", "left"][..],
            &["window", "1a", "resize", "800"],
            &["window", "1a", "resize", "0x600"],
            &["window", "1a", "resize", "800x99999"],
            &["window", "1a", "resize", "+800x600"],
            &["window", "1a", "snap", "middle"],
            &["window", "1a", "snap"],
            &["window", "not-hex", "unsnap"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_core_subcommands_and_aliases() {
        assert!(matches!(
            parse(&["monitors"]).unwrap().command,
            Command::Monitors
        ));
        assert!(matches!(
            parse(&["apps", "1"]).unwrap().command,
            Command::Apps {
                monitor_id: Some(1),
                find: None,
            }
        ));
        assert!(matches!(
            parse(&["windows"]).unwrap().command,
            Command::Apps {
                monitor_id: None,
                find: None,
            }
        ));
        for (args, monitor) in [
            (&["apps", "--find", "Save"][..], None),
            (&["apps", "1", "--find", "Save"], Some(1)),
            (&["windows", "--find", "Save"], None),
        ] {
            assert!(
                matches!(
                    parse(args).unwrap().command,
                    Command::Apps { monitor_id, find: Some(ref text) }
                        if monitor_id == monitor && text == "Save"
                ),
                "{args:?}"
            );
        }
        assert!(matches!(
            parse(&["focus", "0x1A04F2"]).unwrap().command,
            Command::Focus { ref app_id } if app_id == "1a04f2"
        ));
        assert!(matches!(
            parse(&["screenshot", "1a04f2", "-o", "out.png"])
                .unwrap()
                .command,
            Command::Screenshot {
                app_id: Some(_),
                monitor: None,
                output: Some(_),
                no_cleanup: false,
                ..
            }
        ));
        assert!(matches!(
            parse(&["screenshot", "--monitor", "2"]).unwrap().command,
            Command::Screenshot {
                app_id: None,
                monitor: Some(2),
                output: None,
                no_cleanup: false,
                ..
            }
        ));
        assert!(matches!(
            parse(&["screenshot", "--monitor", "1", "--no-cleanup"])
                .unwrap()
                .command,
            Command::Screenshot {
                output: None,
                no_cleanup: true,
                ..
            }
        ));
        assert!(matches!(
            parse(&["ui", "0x1A04F2", "--find", "Save", "--all"]).unwrap().command,
            Command::Ui { ref app_id, find: Some(ref text), all: true }
                if app_id == "1a04f2" && text == "Save"
        ));
        assert!(matches!(
            parse(&["clean"]).unwrap().command,
            Command::Clean {
                all: false,
                policy: false,
                older_than: None,
                keep: None,
                max_size: None,
                dry_run: false,
            }
        ));
        assert!(matches!(
            parse(&[
                "clean",
                "--older-than",
                "30m",
                "--keep",
                "10",
                "--max-size",
                "50MB",
                "--dry-run"
            ])
            .unwrap()
            .command,
            Command::Clean {
                older_than: Some(1_800),
                keep: Some(10),
                max_size: Some(50_000_000),
                dry_run: true,
                ..
            }
        ));
        assert!(matches!(
            parse(&["config"]).unwrap().command,
            Command::Config { action: None }
        ));
        assert!(matches!(
            parse(&[
                "config",
                "set",
                "--max-age",
                "off",
                "--max-files",
                "20",
                "--max-size",
                "100MiB"
            ])
            .unwrap()
            .command,
            Command::Config {
                action: Some(ConfigCommand::Set {
                    max_age: Some(LimitSetting::Off),
                    max_files: Some(LimitSetting::Value(20)),
                    max_size: Some(LimitSetting::Value(104_857_600)),
                    dir: None,
                })
            }
        ));
        assert!(matches!(
            parse(&["config", "reset"]).unwrap().command,
            Command::Config {
                action: Some(ConfigCommand::Reset)
            }
        ));
        assert!(matches!(
            parse(&["move-click", "123,456", "--monitor", "1", "--right"])
                .unwrap()
                .command,
            Command::MoveClick {
                point: Point { x: 123, y: 456 },
                ..
            }
        ));
        assert!(matches!(
            parse(&["move", "-500,200", "--abs"]).unwrap().command,
            Command::Move {
                point: Point { x: -500, y: 200 },
                ..
            }
        ));
        assert!(matches!(
            parse(&["execute", "auto.json", "--delay", "100"])
                .unwrap()
                .command,
            Command::Run { .. }
        ));
        assert!(matches!(
            parse(&["run", "-", "--verbose"]).unwrap().command,
            Command::Run { .. }
        ));
        let cli = parse(&["type", "hello", "--mode", "instant"]).unwrap();
        assert_eq!(cli.command.cli_mode(), Some(ExecutionMode::Instant));
        assert!(matches!(
            cli.command,
            Command::Type {
                ref text,
                delay: None,
                ..
            } if text == "hello"
        ));
        let cli = parse(&["type", "hello", "--delay", "25", "--mode", "human"]).unwrap();
        assert_eq!(cli.command.cli_mode(), Some(ExecutionMode::Human));
        assert!(matches!(
            cli.command,
            Command::Type {
                ref text,
                delay: Some(25),
                ..
            } if text == "hello"
        ));
        let cli = parse(&["run", "-", "--mode", "instant"]).unwrap();
        assert_eq!(cli.command.cli_mode(), Some(ExecutionMode::Instant));
        let cli = parse(&["drag", "1,1", "5,5", "--mode", "instant"]).unwrap();
        assert_eq!(cli.command.cli_mode(), Some(ExecutionMode::Instant));
        assert_eq!(parse(&["type", "x"]).unwrap().command.cli_mode(), None);
        let map = "800x600:800x600+400,200";
        for command in [
            &["move", "1,1", "--map", map][..],
            &["click", "1,1", "--map", map, "--app", "1a"],
            &["double-click", "1,1", "--map", map],
            &["move-click", "1,1", "--map", map],
            &["hold", "5", "1,1", "--map", map],
            &["drag", "1,1", "5,5", "--map", map, "--monitor", "2"],
        ] {
            assert_eq!(parse(command).unwrap().command.cli_map(), map.parse().ok());
        }
    }

    #[test]
    fn rejects_conflicting_and_invalid_arguments() {
        for bad in [
            &["apps", "0"][..],
            &["apps", "--find"],
            &["focus", "not-hex"],
            &["ui"],
            &["ui", "not-hex"],
            &["click", "10,20", "--monitor", "1", "--app", "1a04f2"],
            &["click", "10,20", "--monitor", "1", "--abs"],
            &["click", "--right", "--middle"],
            &["click", "10,20,30"],
            &["screenshot", "1a04f2", "--monitor", "1", "-o", "a.png"],
            &[
                "screenshot",
                "--monitor",
                "1",
                "-o",
                "a.png",
                "--no-cleanup",
            ],
            &[
                "screenshot",
                "--monitor",
                "1",
                "--full",
                "--max-size",
                "800",
            ],
            &["click", "1,1", "--map", "800x600"],
            &["click", "1,1", "--abs", "--map", "8x6:8x6+0,0"],
            &["run", "-", "--map", "8x6:8x6+0,0"],
            &["clean", "--all", "--keep", "5"],
            &["clean", "--policy", "--older-than", "1h"],
            &["clean", "--all", "--policy"],
            &["clean", "--older-than", "10"],
            &["config", "set"],
            &["config", "set", "--max-files", "0"],
            &["config", "set", "--max-age", "0s"],
            &["config", "set", "--max-size", "0B"],
            &["monitors", "--verbose", "--json"],
            &["scroll-up", "0"],
            &["type", "x", "--mode", "turbo"],
            // --mode only exists on commands that move or type.
            &["wait", "10", "--mode", "instant"],
            &["monitors", "--mode", "instant"],
            &["--mode", "instant", "type", "x"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should fail");
        }
    }
}
