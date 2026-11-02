use super::*;

#[test]
fn references_are_bound_to_the_observed_document_and_node() {
    let exposed = HashMap::from([(12, "button".into())]);
    assert_eq!(parse_element("d3-e12", 3, &exposed), Ok(12));
    for reference in ["d2-e12", "d3-e13", "d3-e-1", "d3-e12junk", ""] {
        assert!(parse_element(reference, 3, &exposed).is_err());
    }
}

#[test]
fn ax_candidates_keep_interactive_and_status_nodes_without_values() {
    let tree = json!({"nodes":[
        {"ignored":false,"backendDOMNodeId":1,"role":{"value":"button"},"name":{"value":"Increment"}},
        {"ignored":false,"backendDOMNodeId":2,"role":{"value":"status"},"name":{"value":""}},
        {"ignored":false,"backendDOMNodeId":3,"role":{"value":"StaticText"},"name":{"value":"private text"}},
        {"ignored":true,"backendDOMNodeId":4,"role":{"value":"button"},"name":{"value":"Hidden"}},
        {"ignored":false,"backendDOMNodeId":1,"role":{"value":"button"},"name":{"value":"Duplicate"}},
    ]});
    assert_eq!(
        candidates(&tree, None),
        [
            (1, "button".into(), "Increment".into()),
            (2, "status".into(), "".into())
        ]
    );
    assert_eq!(candidates(&tree, Some("INCREMENT")).len(), 2);
    assert!(!is_interactive("status"));
}

#[test]
fn public_urls_strip_credentials_query_and_fragment() {
    assert_eq!(
        display_url("https://user:password@example.test/path?secret=value#token"),
        "https://example.test/path"
    );
    assert_eq!(
        display_url("http://127.0.0.1:1234/"),
        "http://127.0.0.1:1234/"
    );
    assert_eq!(display_url("about:blank"), "about:blank");
    assert_eq!(compact("áβ🙂z", 3), "áβ🙂");
}

#[test]
fn page_exceptions_do_not_expose_arbitrary_messages() {
    assert_eq!(returned(json!({"exceptionDetails":{"exception":{"description":"Error: Target is obstructed\n at check"}}})).unwrap_err(),"Target is obstructed");
    assert_eq!(
        returned(json!({"exceptionDetails":{"exception":{"description":"secret from the page"}}}))
            .unwrap_err(),
        "Browser observation failed or document changed"
    );
    assert_eq!(returned(json!({"result":{"value":true}})).unwrap(), true);
}

#[test]
fn discovery_refuses_remote_websockets_and_invalid_paths() {
    let address = "ws://127.0.0.1:9222/devtools/browser/abc-123";
    assert_eq!(
        discovery_websocket(&json!({"webSocketDebuggerUrl":address}), 9222).unwrap(),
        address
    );
    for address in [
        "ws://example.test:9222/devtools/browser/abc",
        "ws://127.0.0.1:9000/devtools/browser/abc",
        "ws://127.0.0.1:9222/devtools/browser/abc?extra=1",
        "ws://127.0.0.1:9222/devtools/browser/",
    ] {
        assert!(discovery_websocket(&json!({"webSocketDebuggerUrl":address}), 9222).is_err());
    }
    assert!(discovery_websocket(&json!({}), 9222).is_err());
}

#[tokio::test]
async fn discovery_uses_http11_and_reads_a_fragmented_loopback_response() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected = format!("ws://127.0.0.1:{port}/devtools/browser/abc-123");
    let address = expected.clone();
    let (finished, keep_open) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
            assert!(request.len() < 4096);
        }
        let request = String::from_utf8(request).unwrap();
        assert!(request.starts_with("GET /json/version HTTP/1.1\r\n"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains(&format!("\r\nhost: 127.0.0.1:{port}\r\n"))
        );
        let body = json!({"webSocketDebuggerUrl":address}).to_string();
        for part in [
            "HTTP/1.1 200 OK\r\nContent-Len".to_owned(),
            format!(
                "gth: {}\r\nContent-Type: application/json\r\n\r",
                body.len()
            ),
            "\n".to_owned(),
            body[..8].to_owned(),
            body[8..].to_owned(),
        ] {
            socket.write_all(part.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // A content-length response must complete without waiting for the server to close.
        keep_open.await.unwrap();
    });
    let actual = tokio::time::timeout(Duration::from_secs(2), discover(port))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actual, expected);
    finished.send(()).unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn discovery_refuses_redirects_without_contacting_the_destination() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let destination = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let target_port = destination.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
        }
        socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
    });
    assert!(
        discover(port)
            .await
            .unwrap_err()
            .contains("redirects are refused")
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), destination.accept())
            .await
            .is_err()
    );
    server.await.unwrap();
}

#[test]
fn queries_search_visible_text_and_prioritize_accessible_names() {
    assert!(matches_query("Commit", "Save", Some("SAVE")));
    assert!(matches_query("Commit", "Save", Some("commit")));
    assert!(!matches_query("Commit", "Save", Some("other")));
    let nodes: Vec<_> = (0..60)
        .map(|index| {
            json!({
                "ignored":false,"backendDOMNodeId":index,"role":{"value":"button"},
                "name":{"value":if index == 59 {"Needle"} else {"Other"}},
            })
        })
        .collect();
    let candidates = candidates(&json!({"nodes":nodes}), Some("needle"));
    assert_eq!(candidates.len(), 60);
    assert_eq!(candidates[0].0, 59);
}

#[test]
fn urls_must_be_plain_http_or_https_addresses() {
    for url in [
        "http://127.0.0.1:3789/a.html",
        "https://example.com",
        "https://a.b/c?d=1#e",
    ] {
        assert!(validate_url(url).is_ok(), "{url}");
    }
    for url in [
        "",
        "ftp://example.com",
        "file:///C:/secret.txt",
        "javascript:alert(1)",
        "data:text/html,hi",
        "chrome://settings",
        "about:blank",
        "https://",
        "https:///path",
        "https://exa mple.com",
        "https://example.com/
",
        "https://example.com/	",
        " https://example.com",
        "HTTPS://example.com",
    ] {
        assert!(validate_url(url).is_err(), "{url:?}");
    }
    assert!(validate_url(&format!("https://e.com/{}", "a".repeat(2048))).is_err());
}

#[test]
fn navigation_matches_scheme_host_port_and_path_only() {
    assert!(same_page(
        "http://127.0.0.1:3789/next.html",
        "http://127.0.0.1:3789/next.html"
    ));
    assert!(same_page(
        "http://127.0.0.1:3789/next.html?a=1#b",
        "http://127.0.0.1:3789/next.html"
    ));
    assert!(same_page("https://Example.COM", "https://example.com/"));
    assert!(same_page(
        "https://user:pw@example.com/x",
        "https://example.com/x"
    ));
    assert!(!same_page("https://example.com/x", "https://example.com/y"));
    assert!(!same_page("https://example.com/x", "https://example.com/X"));
    assert!(!same_page("http://example.com/x", "https://example.com/x"));
    assert!(!same_page(
        "http://127.0.0.1:3789/",
        "http://127.0.0.1:3790/"
    ));
    assert!(!same_page(
        "https://example.com/x",
        "https://evil.example.com/x"
    ));
}
