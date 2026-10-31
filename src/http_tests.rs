use std::{future::Future, net::SocketAddr, sync::Arc, time::Duration};

use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequest, CallToolRequestParams, CallToolResult, ClientRequest},
    serde_json::{Value, json},
    service::{PeerRequestOptions, RunningService},
    transport::StreamableHttpClientTransport,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::Notify,
    task::JoinHandle,
};

use super::*;
use crate::{
    input::InputWorker,
    test_support::{Event, FakeMouse, FakeState},
};

type Client = RunningService<RoleClient, ()>;

#[cfg(windows)]
#[tokio::test]
async fn desktop_tools_over_http_reject_stale_targets_without_input() {
    within(async {
        let (mouse, state) = FakeMouse::new();
        let (mouse, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let listener = bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let server = tokio::spawn(serve_with_desktop(
            listener,
            mouse,
            stop.clone(),
            Some(crate::desktop::DesktopService::fake()),
            None,
        ));
        let mut client = ()
            .serve(StreamableHttpClientTransport::from_uri(format!(
                "http://{addr}/mcp"
            )))
            .await
            .unwrap();
        crate::test_support::assert_desktop_tools(&client).await;
        assert!(state.lock().unwrap().events.is_empty());
        client.close().await.unwrap();
        stop.cancel();
        server.await.unwrap().unwrap();
    })
    .await;
}

struct Harness {
    addr: SocketAddr,
    state: Arc<Mutex<FakeState>>,
    moved: Arc<Notify>,
    stop: CancellationToken,
    server: JoinHandle<std::io::Result<()>>,
    _worker: InputWorker,
}

impl Harness {
    async fn start() -> Self {
        let (mut mouse, state) = FakeMouse::new();
        let moved = Arc::new(Notify::new());
        let signal = moved.clone();
        mouse.after_move = Some(Box::new(move || signal.notify_one()));
        let (client, worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let listener = bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let server = tokio::spawn(serve(listener, client, stop.clone()));
        Self {
            addr,
            state,
            moved,
            stop,
            server,
            _worker: worker,
        }
    }

    async fn connect(&self) -> Client {
        ().serve(StreamableHttpClientTransport::from_uri(format!(
            "http://{}/mcp",
            self.addr
        )))
        .await
        .unwrap()
    }

    fn event_count(&self) -> usize {
        self.state.lock().unwrap().events.len()
    }

    /// Sends a request with no abort handle and waits until the fake mouse has started moving.
    async fn start_long_move(&self, client: &Client) -> rmcp::service::RequestHandle<RoleClient> {
        let request = client
            .send_cancellable_request(
                ClientRequest::CallToolRequest(CallToolRequest::new(call(
                    "move_mouse",
                    json!({"x":800,"y":600,"duration_ms":5000}),
                ))),
                PeerRequestOptions::no_options(),
            )
            .await
            .unwrap();
        self.moved.notified().await;
        request
    }

    /// Asserts the fake mouse stops receiving input and never reaches the long move's target.
    async fn assert_motion_stopped(&self) {
        let count = self.event_count();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(self.event_count(), count, "input continued after stopping");
        let state = self.state.lock().unwrap();
        assert_ne!(state.position, (800, 600));
        assert!(state.events.iter().all(|e| matches!(e, Event::Move(_, _))));
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn call(name: &'static str, arguments: Value) -> CallToolRequestParams {
    CallToolRequestParams::new(name).with_arguments(arguments.as_object().unwrap().clone())
}

async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("timed out")
}

fn text(result: &CallToolResult) -> String {
    let wire = rmcp::serde_json::to_value(result).unwrap();
    wire["content"][0]["text"].as_str().unwrap().to_owned()
}

/// Sends one HTTP/1.1 request and returns the whole response (the server closes the connection).
async fn raw(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)]) -> String {
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "raw-test", "version": "1"}
        }
    })
    .to_string();
    let host = format!("{addr}");
    let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        request += &format!("Host: {host}\r\n");
    }
    for (name, value) in headers {
        request += &format!("{name}: {value}\r\n");
    }
    if method == "POST" {
        request += &format!(
            "Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
    } else {
        request += "\r\n";
    }
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

fn status(response: &str) -> u16 {
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn binds_to_loopback_only() {
    let listener = bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(addr.port(), 0);
}

#[tokio::test]
async fn official_client_discovers_tools_and_drives_fake_input() {
    within(async {
        let harness = Harness::start().await;
        let mut client = harness.connect().await;
        assert_eq!(
            client
                .peer_info()
                .unwrap()
                .server_info
                .as_ref()
                .unwrap()
                .name,
            "kernel-mouse-move"
        );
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
        assert!(tools.iter().all(|tool| tool.output_schema.is_some()));
        let result = client
            .call_tool(call("get_mouse_position", json!({})))
            .await
            .unwrap();
        assert_eq!(
            result.structured_content,
            Some(json!({"x":100,"y":100,"width":1000,"height":800,"desktop":{"x":0,"y":0,"width":1000,"height":800}}))
        );
        assert_eq!(
            rmcp::serde_json::from_str::<Value>(&text(&result)).ok(),
            result.structured_content
        );
        let result = client
            .call_tool(call(
                "move_mouse",
                json!({"x":500,"y":400,"duration_ms":100}),
            ))
            .await
            .unwrap();
        assert_eq!(
            result.structured_content,
            Some(json!({"x":500,"y":400,"width":1000,"height":800,"desktop":{"x":0,"y":0,"width":1000,"height":800}}))
        );
        for (name, arguments) in [
            ("click_mouse", json!({"button":"right"})),
            ("scroll_mouse", json!({"amount":-2})),
            ("scroll_mouse", json!({"amount":1,"axis":"horizontal"})),
        ] {
            let result = client.call_tool(call(name, arguments)).await.unwrap();
            assert_ne!(result.is_error, Some(true));
            assert_eq!(result.structured_content, Some(json!({"completed":true})));
        }
        let invalid = client
            .call_tool(call("move_mouse", json!({"x":1000,"y":0})))
            .await;
        assert!(invalid.is_err() || invalid.unwrap().is_error == Some(true));
        let events = harness.state.lock().unwrap().events.clone();
        assert!(events.contains(&Event::Move(500, 400)));
        assert!(events.ends_with(&[
            Event::Button(enigo::Button::Right, enigo::Direction::Press),
            Event::Button(enigo::Button::Right, enigo::Direction::Release),
            Event::Scroll(-1, enigo::Axis::Vertical),
            Event::Scroll(-1, enigo::Axis::Vertical),
            Event::Scroll(1, enigo::Axis::Horizontal),
        ]));
        client.close().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn sessions_share_one_worker_with_a_single_queue_slot() {
    within(async {
        let harness = Harness::start().await;
        let (mut first, second, third) = (
            harness.connect().await,
            harness.connect().await,
            harness.connect().await,
        );
        let long_move = harness.start_long_move(&first).await;
        // The second session waits in the one free queue slot behind the running move.
        let queued = second.peer().clone();
        let queued =
            tokio::spawn(async move { queued.call_tool(call("click_mouse", json!({}))).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let busy = third
            .call_tool(call("get_mouse_position", json!({})))
            .await
            .unwrap();
        assert_eq!(busy.is_error, Some(true));
        assert!(text(&busy).contains("busy"), "{}", text(&busy));
        // Cancelling the move lets the queued click run on the same worker.
        long_move.cancel(Some("test".into())).await.unwrap();
        let result = queued.await.unwrap().unwrap();
        assert_ne!(result.is_error, Some(true));
        assert!(
            harness
                .state
                .lock()
                .unwrap()
                .events
                .contains(&Event::Button(
                    enigo::Button::Left,
                    enigo::Direction::Release
                ))
        );
        first.close().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn explicit_cancellation_stops_http_motion() {
    within(async {
        let harness = Harness::start().await;
        let mut client = harness.connect().await;
        let long_move = harness.start_long_move(&client).await;
        long_move.cancel(Some("test".into())).await.unwrap();
        // A position query waits behind the cancelled move, so it only answers once input stopped.
        let result = client
            .call_tool(call("get_mouse_position", json!({})))
            .await
            .unwrap();
        assert_ne!(result.is_error, Some(true));
        harness.assert_motion_stopped().await;
        client.close().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn deleting_a_session_stops_its_motion_without_affecting_others() {
    within(async {
        let harness = Harness::start().await;
        let (mut doomed, mut other) = (harness.connect().await, harness.connect().await);
        let _long_move = harness.start_long_move(&doomed).await;
        // Closing the official client drops its streams, then sends DELETE. rmcp alone would let the
        // move run on while it drains the deleted session.
        doomed.close().await.unwrap();
        harness.assert_motion_stopped().await;
        let result = other
            .call_tool(call("get_mouse_position", json!({})))
            .await
            .unwrap();
        assert_ne!(result.is_error, Some(true));
        other.close().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn server_stops_promptly_with_open_sessions() {
    within(async {
        let harness = Harness::start().await;
        let client = harness.connect().await;
        harness.stop.cancel();
        for _ in 0..50 {
            if harness.server.is_finished() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            harness.server.is_finished(),
            "server kept running after stop"
        );
        drop(client);
    })
    .await;
}

#[tokio::test]
async fn rejects_browser_origins_foreign_hosts_and_unknown_paths() {
    within(async {
        let harness = Harness::start().await;
        let addr = harness.addr;
        // Control: a non-browser client (no Origin, loopback Host) is accepted.
        let accepted = raw(addr, "POST", "/mcp", &[]).await;
        assert_eq!(status(&accepted), 200, "{accepted}");
        assert!(accepted.to_ascii_lowercase().contains("mcp-session-id"));
        for origin in [
            "https://evil.example",
            "http://localhost:3000",
            "http://127.0.0.1:3789",
            "null",
        ] {
            let response = raw(addr, "POST", "/mcp", &[("Origin", origin)]).await;
            assert_eq!(status(&response), 403, "{origin}: {response}");
            assert!(!response.to_ascii_lowercase().contains("mcp-session-id"));
        }
        // No permissive CORS: preflights are refused and never grant access.
        let preflight = raw(
            addr,
            "OPTIONS",
            "/mcp",
            &[
                ("Origin", "https://evil.example"),
                ("Access-Control-Request-Method", "POST"),
            ],
        )
        .await;
        assert_eq!(status(&preflight), 403);
        assert!(
            !preflight
                .to_ascii_lowercase()
                .contains("access-control-allow")
        );
        // DNS rebinding: a hostile name pointing at 127.0.0.1 is refused by Host.
        let rebound = raw(addr, "POST", "/mcp", &[("Host", "evil.example:3789")]).await;
        assert_eq!(status(&rebound), 403, "{rebound}");
        assert_eq!(status(&raw(addr, "POST", "/elsewhere", &[]).await), 404);
        assert!(harness.state.lock().unwrap().events.is_empty());
    })
    .await;
}
