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

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Mode, String> {
    let (mut http, mut port) = (false, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Mode::Help),
            "--http" if http => return Err("--http was given more than once".into()),
            "--http" => http = true,
            "--port" if port.is_some() => return Err("--port was given more than once".into()),
            "--port" => {
                let value = args.next().ok_or("--port requires a value")?;
                port = Some(
                    value
                        .parse::<u16>()
                        .map_err(|_| format!("Invalid port '{value}': use 0-65535"))?,
                );
            }
            _ => return Err(format!("Unknown argument '{arg}'")),
        }
    }
    match (http, port) {
        (true, port) => Ok(Mode::Http {
            port: port.unwrap_or(DEFAULT_PORT),
        }),
        (false, Some(_)) => Err("--port requires --http".into()),
        (false, None) => Ok(Mode::Stdio),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Mode, String> {
        parse(args.iter().map(|arg| arg.to_string()))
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
            &["--http", "--port", "1", "--port", "2"],
            &["--http", "extra"],
            &["--host", "0.0.0.0"],
            &["--http", "--host", "0.0.0.0"],
        ] {
            assert!(parse_args(args).is_err(), "{args:?} was accepted");
        }
    }
}
