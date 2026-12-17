use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::{
    runner::Target,
    schema::{CropSpec, ExecutionMode, MouseButton, normalize_app_id},
};

#[derive(Debug, Parser)]
#[command(
    name = "kmm",
    version,
    about = "Standalone CLI for smooth local desktop automation",
    disable_help_subcommand = false
)]
pub(crate) struct Cli {
    /// Detailed output for debugging
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// Machine-readable JSON output
    #[arg(long, global = true, conflicts_with = "verbose")]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, Args)]
pub(crate) struct ModeArgs {
    /// Execution mode: 'human' (default: curved mouse, natural typing with typos) or 'instant'
    #[arg(long, value_enum)]
    pub mode: Option<ExecutionMode>,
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

    /// List visible windows (optionally filtered by monitor ID)
    #[command(alias = "windows")]
    Apps {
        /// Optional monitor ID (from 'kmm monitors')
        #[arg(value_parser = parse_positive_u32)]
        monitor_id: Option<u32>,
    },

    /// Focus (and restore if minimized) a window by hex ID
    Focus {
        /// Window hex ID (from 'kmm apps')
        #[arg(value_parser = normalize_app_id)]
        app_id: String,
    },

    /// Capture a 1:1 PNG screenshot of a window or monitor
    Screenshot {
        /// Window hex ID to capture (omit when using --monitor)
        #[arg(value_parser = normalize_app_id, conflicts_with = "monitor")]
        app_id: Option<String>,

        /// Monitor ID to capture instead of a window
        #[arg(long, value_parser = parse_positive_u32, conflicts_with = "app_id")]
        monitor: Option<u32>,

        /// Output PNG file path
        #[arg(short, long)]
        output: PathBuf,

        /// Optional crop rectangle x,y,width,height
        #[arg(long, value_parser = parse_crop)]
        crop: Option<CropSpec>,

        /// Optional maximum edge in pixels (default: 1:1 native)
        #[arg(long, value_parser = parse_positive_u32)]
        max_size: Option<u32>,
    },

    /// Print current cursor coordinates
    Cursor {
        #[command(flatten)]
        target: TargetArgs,
    },

    /// List supported actions and flags
    Actions,

    /// Smoothly move the mouse to x,y
    Move {
        /// Target coordinates x,y
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Point,

        #[command(flatten)]
        target: TargetArgs,

        /// Curved movement duration in ms (100-5000)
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
        button: ButtonArgs,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Smoothly move to x,y and click
    MoveClick {
        /// Target coordinates x,y
        #[arg(value_parser = parse_point, allow_hyphen_values = true)]
        point: Point,

        #[command(flatten)]
        target: TargetArgs,

        #[command(flatten)]
        button: ButtonArgs,

        /// Curved movement duration in ms (100-5000)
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
        button: ButtonArgs,

        #[command(flatten)]
        mode: ModeArgs,
    },

    /// Smoothly drag from x1,y1 to x2,y2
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
        button: ButtonArgs,

        /// Drag movement duration in ms (100-5000)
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
}

const RUN_JSON_HELP: &str = "\
JSON schema example:
  {\"delay_ms\":100,\"mode\":\"human\",\"automations\":[{\"app\":\"1a04f2\",\"actions\":[
    {\"type\":\"focus\",\"value\":\"1a04f2\"},
    {\"type\":\"move-click\",\"value\":[123,456],\"button\":\"left\"},
    {\"type\":\"type\",\"value\":\"Hello!\"},
    {\"type\":\"key\",\"value\":\"enter\"},
    {\"type\":\"wait\",\"value\":250},
    {\"type\":\"scroll-down\",\"value\":3},
    {\"type\":\"hold\",\"value\":500,\"button\":\"right\"},
    {\"type\":\"drag\",\"from\":[10,20],\"to\":[300,400]},
    {\"type\":\"screenshot\",\"output\":\"out.png\"}
  ]}]}

Modes (on file, block, or action): \"mode\":\"human\" (default) | \"mode\":\"instant\"
Targets (on block or action): \"monitor\":1 | \"app\":\"<hex>\" | \"abs\":true
Action types: focus, move, click, double-click, move-click, hold, drag, scroll-up, scroll-down, type, key, wait, screenshot";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        let mut full = vec!["kmm"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full)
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
                monitor_id: Some(1)
            }
        ));
        assert!(matches!(
            parse(&["windows"]).unwrap().command,
            Command::Apps { monitor_id: None }
        ));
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
                ..
            }
        ));
        assert!(matches!(
            parse(&["screenshot", "--monitor", "2", "-o", "m.png"])
                .unwrap()
                .command,
            Command::Screenshot {
                app_id: None,
                monitor: Some(2),
                ..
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
    }

    #[test]
    fn rejects_conflicting_and_invalid_arguments() {
        for bad in [
            &["apps", "0"][..],
            &["focus", "not-hex"],
            &["click", "10,20", "--monitor", "1", "--app", "1a04f2"],
            &["click", "10,20", "--monitor", "1", "--abs"],
            &["click", "--right", "--middle"],
            &["click", "10,20,30"],
            &["screenshot", "1a04f2", "--monitor", "1", "-o", "a.png"],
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
