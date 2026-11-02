use std::time::Duration;

use rmcp::{
    ServiceExt,
    model::CallToolRequestParams,
    serde_json::{Value, json},
};

use super::*;
use crate::test_support::{Event, FakeMouse};

#[cfg(windows)]
#[tokio::test]
async fn desktop_tools_over_stdio_reject_stale_targets_without_input() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mouse, state) = FakeMouse::new();
        let (mouse, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let (server_io, client_io) = tokio::io::duplex(65536);
        let (server, client) = tokio::join!(
            MouseServer::new(mouse)
                .with_desktop(Some(crate::desktop::DesktopService::fake()))
                .serve(server_io),
            ().serve(client_io)
        );
        let mut server = server.unwrap();
        let mut client = client.unwrap();
        crate::test_support::assert_desktop_tools(&client).await;
        assert!(state.lock().unwrap().events.is_empty());
        client.close().await.unwrap();
        server.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn desktop_cancellation_and_deleted_sessions_stop_before_work_is_polled() {
    let (mouse, state) = FakeMouse::new();
    let (mouse, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let handler = MouseServer::new(mouse);
    let (server_io, client_io) = tokio::io::duplex(65536);
    let (server, client) = tokio::join!(handler.clone().serve(server_io), ().serve(client_io));
    let mut server = server.unwrap();
    let mut client = client.unwrap();
    for session_deleted in [false, true] {
        let mut context = RequestContext::new(
            rmcp::model::NumberOrString::Number(1),
            server.peer().clone(),
        );
        if session_deleted {
            let (parts, ()) = axum::http::Request::builder()
                .header("mcp-session-id", "deleted")
                .body(())
                .unwrap()
                .into_parts();
            context.extensions.insert(parts);
            handler
                .sessions
                .deleted(&context.extensions)
                .unwrap()
                .cancel();
        } else {
            context.ct.cancel();
        }
        let polled = std::cell::Cell::new(false);
        let result = handler
            .desktop_request(context, async {
                polled.set(true);
                Ok(())
            })
            .await;
        assert!(result.unwrap_err().contains("cancelled"));
        assert!(!polled.get());
    }
    assert!(state.lock().unwrap().events.is_empty());
    client.close().await.unwrap();
    server.close().await.unwrap();
}

fn call(name: &'static str, arguments: Value) -> CallToolRequestParams {
    CallToolRequestParams::new(name).with_arguments(arguments.as_object().unwrap().clone())
}

#[cfg(windows)]
#[test]
fn browser_tool_schemas_require_a_postcondition_and_expose_dispatch_states() {
    let tools = MouseServer::browser_tool_router().list_all();
    let mut names: Vec<_> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "click_element",
            "fill_field",
            "navigate",
            "observe_browser",
            "scroll_element",
            "select_tab"
        ]
    );
    let click = tools
        .iter()
        .find(|tool| tool.name == "click_element")
        .unwrap();
    let schema = rmcp::serde_json::to_value(&click.input_schema).unwrap();
    for required in ["window_id", "tab_id", "element_id", "expect"] {
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!(required))
        );
    }
    assert_eq!(schema["additionalProperties"], false);
    let output = rmcp::serde_json::to_value(&click.output_schema).unwrap();
    let definitions = output["$defs"].as_object().unwrap();
    assert_eq!(
        definitions["CommandState"]["enum"],
        json!(["not_sent", "sent", "unknown"])
    );
    assert_eq!(
        definitions["EventState"]["enum"],
        json!(["received", "unobserved"])
    );
    assert_eq!(
        definitions["ResultState"]["enum"],
        json!(["confirmed", "unconfirmed"])
    );
}

#[cfg(windows)]
#[test]
fn new_browser_tools_declare_bounded_strict_inputs_and_result_states() {
    let tools = MouseServer::browser_tool_router().list_all();
    let schema = |name: &str| {
        let tool = tools.iter().find(|tool| tool.name == name).unwrap();
        (
            rmcp::serde_json::to_value(&tool.input_schema).unwrap(),
            rmcp::serde_json::to_value(&tool.output_schema).unwrap(),
        )
    };
    for (name, required) in [
        ("select_tab", &["window_id", "tab_id"][..]),
        ("navigate", &["window_id", "tab_id", "url"]),
        ("fill_field", &["window_id", "tab_id", "element_id", "text"]),
        ("scroll_element", &["window_id", "tab_id", "amount"]),
    ] {
        let (input, output) = schema(name);
        assert_eq!(input["type"], "object", "{name}");
        assert_eq!(input["additionalProperties"], false, "{name}");
        for key in ["anyOf", "oneOf", "allOf"] {
            assert!(input.get(key).is_none(), "{name} {key}");
        }
        for field in required {
            assert!(
                input["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(field))
            );
        }
        assert_eq!(
            output["$defs"]["CommandState"]["enum"],
            json!(["not_sent", "sent", "unknown"]),
            "{name}"
        );
    }
    assert_eq!(schema("navigate").0["properties"]["url"]["maxLength"], 2048);
    assert_eq!(
        schema("fill_field").0["properties"]["text"]["maxLength"],
        1000
    );
    let scroll = &schema("scroll_element").0["properties"]["amount"];
    assert_eq!(
        (&scroll["minimum"], &scroll["maximum"]),
        (&json!(-100), &json!(100))
    );
    // The entered text must never be part of a result.
    let (_, fill) = schema("fill_field");
    let properties = fill["properties"].as_object().unwrap();
    assert!(properties.contains_key("value_matches") && properties.contains_key("length"));
    assert!(!properties.contains_key("text") && !properties.contains_key("value"));
}

#[tokio::test]
async fn mcp_discovers_tools_and_executes_against_fake_input() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mouse, state) = FakeMouse::new();
        let (mouse, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let (server_io, client_io) = tokio::io::duplex(65536);
        let (server, client) = tokio::join!(
            MouseServer::new(mouse).serve(server_io),
            ().serve(client_io)
        );
        let mut server = server.unwrap();
        let mut client = client.unwrap();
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
            Some(
                json!({"x":100,"y":100,"width":1000,"height":800,"desktop":{"x":0,"y":0,"width":1000,"height":800}})
            )
        );
        let wire = rmcp::serde_json::to_value(&result).unwrap();
        assert_eq!(wire["content"][0]["type"], "text");
        let text: Value =
            rmcp::serde_json::from_str(wire["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(Some(text), result.structured_content);
        let result = client
            .call_tool(call(
                "move_mouse",
                json!({"x":500,"y":400,"duration_ms":100}),
            ))
            .await
            .unwrap();
        assert_eq!(
            result.structured_content,
            Some(
                json!({"x":500,"y":400,"width":1000,"height":800,"desktop":{"x":0,"y":0,"width":1000,"height":800}})
            )
        );
        for arguments in [
            json!({}),
            json!({"button":"right"}),
            json!({"button":"middle"}),
        ] {
            let result = client
                .call_tool(call("click_mouse", arguments))
                .await
                .unwrap();
            assert_ne!(result.is_error, Some(true));
            assert_eq!(result.structured_content, Some(json!({"completed":true})));
        }
        for arguments in [
            json!({"amount":-2}),
            json!({"amount":3,"axis":"horizontal"}),
        ] {
            let result = client
                .call_tool(call("scroll_mouse", arguments))
                .await
                .unwrap();
            assert_ne!(result.is_error, Some(true));
            assert_eq!(result.structured_content, Some(json!({"completed":true})));
        }
        {
            let state = state.lock().unwrap();
            for button in [
                enigo::Button::Left,
                enigo::Button::Right,
                enigo::Button::Middle,
            ] {
                assert!(
                    state
                        .events
                        .contains(&Event::Button(button, enigo::Direction::Press))
                );
                assert!(
                    state
                        .events
                        .contains(&Event::Button(button, enigo::Direction::Release))
                );
            }
            assert_eq!(
                state
                    .events
                    .iter()
                    .filter(|event| **event == Event::Scroll(-1, enigo::Axis::Vertical))
                    .count(),
                2
            );
            assert_eq!(
                state
                    .events
                    .iter()
                    .filter(|event| **event == Event::Scroll(1, enigo::Axis::Horizontal))
                    .count(),
                3
            );
        }
        client.close().await.unwrap();
        server.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mcp_rejects_bad_arguments_without_input() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mouse, state) = FakeMouse::new();
        let (mouse, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let (server_io, client_io) = tokio::io::duplex(65536);
        let (server, client) = tokio::join!(
            MouseServer::new(mouse).serve(server_io),
            ().serve(client_io)
        );
        let mut server = server.unwrap();
        let mut client = client.unwrap();
        for (name, arguments) in [
            ("move_mouse", json!({"x":-1,"y":0})),
            ("move_mouse", json!({"x":1000,"y":0})),
            ("move_mouse", json!({"x":1,"y":1,"duration_ms":99})),
            ("move_mouse", json!({"x":1,"y":1,"duration_ms":5001})),
            ("move_mouse", json!({"x":1.5,"y":1})),
            ("move_mouse", json!({"y":1})),
            ("move_mouse", json!({"x":1,"y":1,"duration_ms":-1})),
            ("move_mouse", json!({"x":1,"y":1,"extra":true})),
            ("click_mouse", json!({"button":"invalid"})),
            ("scroll_mouse", json!({"amount":101})),
            ("scroll_mouse", json!({"amount":1,"axis":"invalid"})),
        ] {
            match client.call_tool(call(name, arguments)).await {
                Err(_) => {}
                Ok(result) => {
                    assert_eq!(result.is_error, Some(true), "{name} accepted invalid input")
                }
            }
        }
        assert!(state.lock().unwrap().events.is_empty());
        client.close().await.unwrap();
        server.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mcp_reports_input_failure_as_a_tool_error() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mouse, state) = FakeMouse::new();
        state
            .lock()
            .unwrap()
            .failures
            .push(Event::Button(enigo::Button::Left, enigo::Direction::Press));
        let (mouse, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let (server_io, client_io) = tokio::io::duplex(65536);
        let (server, client) = tokio::join!(
            MouseServer::new(mouse).serve(server_io),
            ().serve(client_io)
        );
        let mut server = server.unwrap();
        let mut client = client.unwrap();
        let result = client
            .call_tool(call("click_mouse", json!({})))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert!(result.structured_content.is_none());
        assert_eq!(
            state.lock().unwrap().events.last(),
            Some(&Event::Button(
                enigo::Button::Left,
                enigo::Direction::Release
            ))
        );
        client.close().await.unwrap();
        server.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mcp_cancellation_and_disconnect_stop_long_motion() {
    use rmcp::{
        model::{CallToolRequest, ClientRequest},
        service::PeerRequestOptions,
    };

    for disconnect in [false, true] {
        tokio::time::timeout(Duration::from_secs(3), async {
            let (mut mouse, state) = FakeMouse::new();
            let (started, ready) = tokio::sync::oneshot::channel();
            let mut started = Some(started);
            mouse.after_move = Some(Box::new(move || {
                if let Some(started) = started.take() {
                    let _ = started.send(());
                }
            }));
            let (mouse, worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
            let (server_io, client_io) = tokio::io::duplex(65536);
            let (reader, writer) = tokio::io::split(server_io);
            let transport = (
                DisconnectReader {
                    inner: reader,
                    shutdown: worker.shutdown_token(),
                },
                writer,
            );
            let (server, client) = tokio::join!(
                MouseServer::new(mouse).serve(transport),
                ().serve(client_io)
            );
            let server = server.unwrap();
            let mut client = client.unwrap();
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
            ready.await.unwrap();
            if disconnect {
                client.close().await.unwrap();
                server.waiting().await.unwrap();
            } else {
                request
                    .cancel(Some("test cancellation".into()))
                    .await
                    .unwrap();
                // A position query waits behind the cancelled operation, proving the worker stopped it.
                let result = client
                    .call_tool(call("get_mouse_position", json!({})))
                    .await
                    .unwrap();
                assert_ne!(result.is_error, Some(true));
                client.close().await.unwrap();
                server.waiting().await.unwrap();
            }
            let state = state.lock().unwrap();
            assert_ne!(state.position, (800, 600));
            assert!(
                state
                    .events
                    .iter()
                    .all(|event| matches!(event, Event::Move(_, _)))
            );
        })
        .await
        .unwrap();
    }
}
