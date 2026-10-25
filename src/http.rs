use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    extract::{Request, State},
    http::{Method, request::Parts},
    middleware::{self, Next},
    response::Response,
};
use rmcp::{
    model::Extensions,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::{input::MouseClient, server::MouseServer};

const SESSION_HEADER: &str = "mcp-session-id";

/// Per-session tokens cancelled when a client deletes its HTTP session.
///
/// rmcp keeps running a deleted session's handlers while it drains the session (up to 5 s),
/// which is long enough for a whole move. Tool calls race this token to stop input at once.
#[derive(Clone, Default)]
pub(crate) struct Sessions(Arc<Mutex<HashMap<String, CancellationToken>>>);

impl Sessions {
    /// The deletion token for the HTTP session behind a request; `None` for stdio or stateless calls.
    pub(crate) fn deleted(&self, extensions: &Extensions) -> Option<CancellationToken> {
        let id = extensions
            .get::<Parts>()?
            .headers
            .get(SESSION_HEADER)?
            .to_str()
            .ok()?;
        // ponytail: entries (id + token) are kept for the process lifetime so a call that races
        // a delete still sees it cancelled; evict them if very long-lived servers need it.
        Some(
            self.0
                .lock()
                .unwrap()
                .entry(id.to_owned())
                .or_default()
                .clone(),
        )
    }

    fn delete(&self, id: &str) {
        self.0
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_default()
            .cancel();
    }
}

/// Binds loopback only; `0` asks the OS for a free port.
pub(crate) async fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

/// Serves `/mcp` on `listener` until `stop` is cancelled. Every session shares `mouse`, so the
/// single input thread keeps serializing operations and reporting a busy queue.
pub(crate) async fn serve(
    listener: TcpListener,
    mouse: MouseClient,
    stop: CancellationToken,
) -> std::io::Result<()> {
    serve_configured(
        listener,
        mouse,
        stop,
        #[cfg(windows)]
        None,
        #[cfg(windows)]
        None,
    )
    .await
}

#[cfg(windows)]
pub(crate) async fn serve_with_desktop(
    listener: TcpListener,
    mouse: MouseClient,
    stop: CancellationToken,
    desktop: Option<crate::desktop::DesktopService>,
    browser: Option<crate::browser_action::BrowserService>,
) -> std::io::Result<()> {
    serve_configured(listener, mouse, stop, desktop, browser).await
}

async fn serve_configured(
    listener: TcpListener,
    mouse: MouseClient,
    stop: CancellationToken,
    #[cfg(windows)] desktop: Option<crate::desktop::DesktopService>,
    #[cfg(windows)] browser: Option<crate::browser_action::BrowserService>,
) -> std::io::Result<()> {
    let sessions = Sessions::default();
    let server = MouseServer::new(mouse).with_sessions(sessions.clone());
    #[cfg(windows)]
    let server = server.with_desktop(desktop).with_browser(browser);
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        // The default Host allowlist is loopback-only (DNS rebinding). Browsers always send
        // Origin, other clients do not, so an empty allowlist rejects only browser origins.
        StreamableHttpServerConfig::default()
            .enforce_origin_validation()
            .with_cancellation_token(stop.child_token()),
    );
    let app = Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn_with_state(
            sessions,
            end_deleted_session,
        ));
    axum::serve(listener, app)
        .with_graceful_shutdown(stop.cancelled_owned())
        .await
}

/// After rmcp accepts a session DELETE (so Host and Origin were validated), stop its input.
async fn end_deleted_session(
    State(sessions): State<Sessions>,
    request: Request,
    next: Next,
) -> Response {
    let deleted = (request.method() == Method::DELETE)
        .then(|| request.headers().get(SESSION_HEADER)?.to_str().ok())
        .flatten()
        .map(str::to_owned);
    let response = next.run(request).await;
    if response.status().is_success()
        && let Some(id) = deleted
    {
        sessions.delete(&id);
    }
    response
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
