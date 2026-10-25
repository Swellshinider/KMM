use std::{process::Stdio, time::Duration};

use rmcp::{ServiceExt, transport::StreamableHttpClientTransport};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, ChildStderr, Command},
};

const BINARY: &str = env!("CARGO_BIN_EXE_kernel-mouse-move");

fn command(args: &[&str]) -> Command {
    let mut command = Command::new(BINARY);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn run_to_exit(args: &[&str]) -> std::process::Output {
    tokio::time::timeout(
        Duration::from_secs(10),
        command(args).spawn().unwrap().wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn help_explains_usage_on_stdout() {
    let output = run_to_exit(&["--help"]).await;
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for expected in ["--http", "--port", "3789", "127.0.0.1", "no authentication"] {
        assert!(help.contains(expected), "help lacks {expected}: {help}");
    }
}

#[tokio::test]
async fn invalid_arguments_fail_before_serving() {
    for args in [
        &["--port", "8080"][..],
        &["--http", "--port"],
        &["--http", "--port", "70000"],
        &["--http", "--host", "0.0.0.0"],
        &["serve"],
    ] {
        let output = run_to_exit(args).await;
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?} wrote to stdout");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("Usage:"), "{args:?}: {stderr}");
    }
}

#[tokio::test]
async fn occupied_port_is_reported_and_exits() {
    let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = occupied.local_addr().unwrap().port().to_string();
    let output = run_to_exit(&["--http", "--port", &port]).await;
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains(&format!("Cannot listen on 127.0.0.1:{port}")),
        "{stderr}"
    );
}

/// Starts the real binary on a free port and returns the endpoint it reports on stderr.
async fn start_http() -> (Child, String, ChildStderr) {
    let mut child = command(&["--http", "--port", "0"]).spawn().unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut lines = BufReader::new(stderr).lines();
    let endpoint = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some(endpoint) = line.strip_prefix("Streamable HTTP MCP endpoint: ") {
                return endpoint.to_owned();
            }
        }
        panic!("server exited before reporting its endpoint");
    })
    .await
    .unwrap();
    (child, endpoint, lines.into_inner().into_inner())
}

#[tokio::test]
async fn http_binary_listens_on_loopback_and_speaks_mcp() {
    let (mut child, endpoint, _stderr) = start_http().await;
    assert!(endpoint.starts_with("http://127.0.0.1:"), "{endpoint}");
    assert!(endpoint.ends_with("/mcp"), "{endpoint}");
    assert!(
        !endpoint.ends_with(":0/mcp"),
        "port 0 must resolve: {endpoint}"
    );
    // Only discovery: the test never sends mouse input.
    let mut client = tokio::time::timeout(
        Duration::from_secs(10),
        ().serve(StreamableHttpClientTransport::from_uri(endpoint)),
    )
    .await
    .unwrap()
    .unwrap();
    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<_> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "click_mouse",
            "get_mouse_position",
            "move_mouse",
            "scroll_mouse"
        ]
    );
    client.close().await.unwrap();
    child.kill().await.unwrap();
}
