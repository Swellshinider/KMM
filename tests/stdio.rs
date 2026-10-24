use std::{process::Stdio, time::Duration};

use rmcp::serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[tokio::test]
async fn binary_stdout_contains_only_mcp_messages_and_exits_on_eof() {
    check_stdio("2025-11-25", Some("2025-11-25")).await;
    check_stdio("2026-07-28", Some("2025-11-25")).await;
}

#[tokio::test]
async fn legacy_mcp_clients_can_initialize_and_discover_tools() {
    for version in ["2024-11-05", "2025-03-26", "2025-06-18"] {
        check_stdio(version, Some(version)).await;
    }
}

#[tokio::test]
async fn current_mcp_clients_can_discover_without_initialize() {
    check_stdio("2026-07-28", None).await;
}

async fn check_stdio(protocol_version: &str, negotiated_version: Option<&str>) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_kernel-mouse-move"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        if let Some(negotiated_version) = negotiated_version {
            let initialize = json!({
                "jsonrpc":"2.0", "id":1, "method":"initialize",
                "params": {
                    "protocolVersion":protocol_version, "capabilities":{},
                    "clientInfo":{"name":"stdio-test","version":"1"}
                }
            });
            stdin
                .write_all(format!("{initialize}\n").as_bytes())
                .await
                .unwrap();
            stdin.flush().await.unwrap();
            let response: Value =
                rmcp::serde_json::from_str(&stdout.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(response["id"], 1);
            assert_eq!(
                response["result"]["serverInfo"]["name"],
                "kernel-mouse-move"
            );
            assert_eq!(response["result"]["protocolVersion"], negotiated_version);
            assert_eq!(response["result"]["capabilities"]["tools"], json!({}));
            assert!(response.get("error").is_none());
            stdin
                .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
                .await
                .unwrap();
        }
        let meta = if negotiated_version.is_none() {
            json!({
                "io.modelcontextprotocol/protocolVersion": protocol_version,
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {"name":"stdio-test","version":"1"}
            })
        } else {
            json!({})
        };
        let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":meta}});
        stdin
            .write_all(format!("{list}\n").as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
        let response: Value =
            rmcp::serde_json::from_str(&stdout.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(response["id"], 2);
        assert_eq!(response["result"]["tools"].as_array().unwrap().len(), 4);
        let tools = response["result"]["tools"].as_array().unwrap();
        let mut names: Vec<_> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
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
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
            for keyword in ["anyOf", "oneOf", "allOf"] {
                assert!(tool["inputSchema"].get(keyword).is_none());
            }
        }
        if negotiated_version.is_some() {
            let ping = json!({
                "jsonrpc":"2.0","id":"ping-test","method":"ping","params":{"_meta":meta}
            });
            stdin
                .write_all(format!("{ping}\n").as_bytes())
                .await
                .unwrap();
            stdin.flush().await.unwrap();
            let response: Value =
                rmcp::serde_json::from_str(&stdout.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(response["id"], "ping-test");
            assert_eq!(response["result"], json!({}), "{response}");
        }
        drop(stdin);
        while let Some(line) = stdout.next_line().await.unwrap() {
            let message: Value = rmcp::serde_json::from_str(&line).unwrap();
            assert_eq!(message["jsonrpc"], "2.0");
        }
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
