pub(crate) const DEFAULT_PORT: u16 = 3789;

pub(crate) const USAGE: &str = "\
Kernel Mouse Move: a local MCP server for smooth mouse control.

Usage:
  kernel-mouse-move                 Serve MCP over stdio (default)
  kernel-mouse-move --http [--port PORT]
                                    Serve MCP over Streamable HTTP at
                                    http://127.0.0.1:PORT/mcp (default port 3789)
  kernel-mouse-move --help          Show this help

Options:
  --http         Listen on 127.0.0.1 only, never on other interfaces
  --port PORT    HTTP port, 0-65535 (0 picks a free port); requires --http
  --desktop      Enable Windows window discovery, activation, and screenshots.
                 Ctrl+Alt+F9 stops input until the server is restarted.
  --browser-cdp-port PORT
                 Enable Windows browser and desktop tools through CDP on 127.0.0.1:PORT.
                 Start a dedicated Chrome/Edge profile separately.
                 Ctrl+Alt+F9 stops input until the server is restarted.
  -h, --help     Show this help

The HTTP endpoint has no authentication: any local process that can reach it
controls the mouse. Register it only in trusted local clients. The actual
endpoint is printed to stderr after the server starts listening.
";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Stdio,
    Http { port: u16 },
    Help,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub mode: Mode,
    pub browser_cdp_port: Option<u16>,
    pub desktop: bool,
}

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Config, String> {
    let (mut http, mut port, mut browser_cdp_port) = (false, None, None);
    let mut desktop = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(Config {
                    mode: Mode::Help,
                    browser_cdp_port: None,
                    desktop: false,
                });
            }
            "--http" if http => return Err("--http was given more than once".into()),
            "--http" => http = true,
            "--desktop" if desktop => return Err("--desktop was given more than once".into()),
            "--desktop" => desktop = true,
            "--port" if port.is_some() => return Err("--port was given more than once".into()),
            "--port" => {
                let value = args.next().ok_or("--port requires a value")?;
                port = Some(
                    value
                        .parse::<u16>()
                        .map_err(|_| format!("Invalid port '{value}': use 0-65535"))?,
                );
            }
            "--browser-cdp-port" if browser_cdp_port.is_some() => {
                return Err("--browser-cdp-port was given more than once".into());
            }
            "--browser-cdp-port" => {
                let value = args.next().ok_or("--browser-cdp-port requires a value")?;
                let parsed = value
                    .parse::<u16>()
                    .map_err(|_| "Browser CDP port must be 1-65535".to_string())?;
                if parsed == 0 {
                    return Err("Browser CDP port must be 1-65535".into());
                }
                browser_cdp_port = Some(parsed);
            }
            _ => return Err(format!("Unknown argument '{arg}'")),
        }
    }
    #[cfg(not(windows))]
    if browser_cdp_port.is_some() {
        return Err("Browser tools currently require Windows".into());
    }
    #[cfg(not(windows))]
    if desktop {
        return Err("Desktop tools currently require Windows".into());
    }
    let mode = match (http, port) {
        (true, port) => Mode::Http {
            port: port.unwrap_or(DEFAULT_PORT),
        },
        (false, Some(_)) => return Err("--port requires --http".into()),
        (false, None) => Mode::Stdio,
    };
    Ok(Config {
        mode,
        browser_cdp_port,
        desktop: desktop || browser_cdp_port.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Mode, String> {
        parse(args.iter().map(|arg| arg.to_string())).map(|config| config.mode)
    }

    #[test]
    fn accepts_documented_forms() {
        assert_eq!(parse_args(&[]), Ok(Mode::Stdio));
        assert_eq!(parse_args(&["--http"]), Ok(Mode::Http { port: 3789 }));
        assert_eq!(
            parse_args(&["--http", "--port", "0"]),
            Ok(Mode::Http { port: 0 })
        );
        assert_eq!(
            parse_args(&["--port", "65535", "--http"]),
            Ok(Mode::Http { port: 65535 })
        );
        assert_eq!(parse_args(&["--help"]), Ok(Mode::Help));
        assert_eq!(parse_args(&["--http", "-h"]), Ok(Mode::Help));
    }

    #[test]
    fn rejects_invalid_arguments() {
        for args in [
            &["--port", "8080"][..],
            &["--http", "--port"],
            &["--http", "--port", "65536"],
            &["--http", "--port", "-1"],
            &["--http", "--port", "abc"],
            &["--http", "--http"],
            &["--desktop", "--desktop"],
            &["--browser-cdp-port"],
            &["--browser-cdp-port", "0"],
            &["--browser-cdp-port", "65536"],
            &["--browser-cdp-port", "http://example.com"],
            &["--browser-cdp-port", "9222", "--browser-cdp-port", "9223"],
            &["--http", "--port", "1", "--port", "2"],
            &["--http", "extra"],
            &["--host", "0.0.0.0"],
            &["--http", "--host", "0.0.0.0"],
        ] {
            assert!(parse_args(args).is_err(), "{args:?} was accepted");
        }
    }

    #[test]
    fn browser_port_is_opt_in_and_platform_scoped() {
        assert_eq!(parse(Vec::<String>::new()).unwrap().browser_cdp_port, None);
        for (args, expected_mode) in [
            (vec!["--browser-cdp-port", "9222"], Mode::Stdio),
            (
                vec!["--http", "--browser-cdp-port", "9222"],
                Mode::Http { port: DEFAULT_PORT },
            ),
        ] {
            let parsed = parse(args.into_iter().map(String::from));
            #[cfg(windows)]
            assert_eq!(
                parsed.unwrap(),
                Config {
                    mode: expected_mode,
                    browser_cdp_port: Some(9222),
                    desktop: true,
                }
            );
            #[cfg(not(windows))]
            {
                let _ = expected_mode;
                assert!(parsed.unwrap_err().contains("Windows"));
            }
        }
    }

    #[test]
    fn desktop_is_independent_opt_in_and_platform_scoped() {
        assert!(!parse(Vec::<String>::new()).unwrap().desktop);
        for args in [vec!["--desktop"], vec!["--http", "--desktop"]] {
            let parsed = parse(args.into_iter().map(String::from));
            #[cfg(windows)]
            assert!(parsed.unwrap().desktop);
            #[cfg(not(windows))]
            assert!(parsed.unwrap_err().contains("Windows"));
        }
    }
}
