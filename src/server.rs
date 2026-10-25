use rmcp::{
    Json, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, ReadBuf};
use tokio_util::sync::CancellationToken;

use crate::{
    http::Sessions,
    input::{MouseClient, Operation, Position},
};

#[cfg(windows)]
use crate::browser_action::{
    BrowserService, ClickResult, ElementClickParams, ObserveParams, ObservedBrowser,
};

pub(crate) struct DisconnectReader<R> {
    pub inner: R,
    pub shutdown: CancellationToken,
}

impl<R: AsyncRead + Unpin> AsyncRead for DisconnectReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let has_space = buf.remaining() > 0;
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        // Stop input before the SDK begins draining handlers after a disconnect.
        if matches!(result, Poll::Ready(Err(_)))
            || (matches!(result, Poll::Ready(Ok(()))) && has_space && buf.filled().len() == before)
        {
            self.shutdown.cancel();
        }
        result
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MoveParams {
    #[schemars(range(min = 0))]
    pub x: i32,
    #[schemars(range(min = 0))]
    pub y: i32,
    /// Movement duration in milliseconds; omitted means a distance-based duration.
    #[schemars(range(min = 100, max = 5000))]
    pub duration_ms: Option<u64>,
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ClickParams {
    #[serde(default)]
    button: MouseButton,
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ScrollAxis {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScrollParams {
    /// Wheel steps: positive scrolls down/right, negative scrolls up/left.
    #[schemars(range(min = -100, max = 100))]
    amount: i32,
    #[serde(default)]
    axis: ScrollAxis,
}

#[derive(Serialize, JsonSchema)]
struct Completion {
    completed: bool,
}

#[derive(Clone)]
pub(crate) struct MouseServer {
    mouse: MouseClient,
    sessions: Sessions,
    #[cfg(windows)]
    browser: Option<BrowserService>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl MouseServer {
    pub(crate) fn new(mouse: MouseClient) -> Self {
        Self {
            mouse,
            sessions: Sessions::default(),
            #[cfg(windows)]
            browser: None,
            tool_router: Self::tool_router(),
        }
    }

    pub(crate) fn with_sessions(mut self, sessions: Sessions) -> Self {
        self.sessions = sessions;
        self
    }

    /// Runs an operation until it finishes, the request is cancelled, or its HTTP session is deleted.
    async fn run(
        &self,
        operation: Operation,
        context: RequestContext<RoleServer>,
    ) -> Result<Position, String> {
        let deleted = self.sessions.deleted(&context.extensions);
        tokio::select! {
            result = self.mouse.execute(operation, context.ct) => result,
            // Dropping the pending call also tells the input thread to stop.
            () = async {
                match deleted {
                    Some(deleted) => deleted.cancelled().await,
                    None => std::future::pending().await,
                }
            } => Err("Mouse operation cancelled: session closed".into()),
        }
    }

    #[tool(
        description = "Read cursor coordinates and primary-display width/height in native pixel units.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_mouse_position(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<Position>, String> {
        self.run(Operation::Position, context).await.map(Json)
    }

    #[tool(
        description = "Move smoothly along a curved path to absolute primary-display coordinates. Duration is 100–5000 ms when specified; default is distance-based.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn move_mouse(
        &self,
        Parameters(params): Parameters<MoveParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<Position>, String> {
        self.run(
            Operation::Move {
                x: params.x,
                y: params.y,
                duration_ms: params.duration_ms,
            },
            context,
        )
        .await
        .map(Json)
    }

    #[tool(
        description = "Click once at the current primary-display position. Button defaults to left. This may activate or modify the application under the cursor.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn click_mouse(
        &self,
        Parameters(params): Parameters<ClickParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<Completion>, String> {
        let button = match params.button {
            MouseButton::Left => enigo::Button::Left,
            MouseButton::Right => enigo::Button::Right,
            MouseButton::Middle => enigo::Button::Middle,
        };
        self.run(Operation::Click(button), context).await?;
        Ok(Json(Completion { completed: true }))
    }

    #[tool(
        description = "Scroll at the current primary-display position by -100 to 100 wheel steps. Positive means down/right; negative means up/left. Axis defaults to vertical.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn scroll_mouse(
        &self,
        Parameters(params): Parameters<ScrollParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<Completion>, String> {
        let axis = match params.axis {
            ScrollAxis::Vertical => enigo::Axis::Vertical,
            ScrollAxis::Horizontal => enigo::Axis::Horizontal,
        };
        self.run(
            Operation::Scroll {
                amount: params.amount,
                axis,
            },
            context,
        )
        .await?;
        Ok(Json(Completion { completed: true }))
    }
}

#[cfg(windows)]
#[tool_router(router = browser_tool_router)]
impl MouseServer {
    pub(crate) fn with_browser(mut self, browser: Option<BrowserService>) -> Self {
        if browser.is_some() {
            self.tool_router += Self::browser_tool_router();
        }
        self.browser = browser;
        self
    }

    #[tool(
        description = "Observe the current tab of the dedicated Chrome/Edge window. Returns compact element references, roles, names and bounds. Optional query filters names/text; references expire on navigation or replacement.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn observe_browser(
        &self,
        Parameters(params): Parameters<ObserveParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ObservedBrowser>, String> {
        let browser = self.browser.as_ref().ok_or("Browser tools are disabled")?;
        let deleted = self.sessions.deleted(&context.extensions);
        tokio::select! {
            result = browser.observe(params.query.as_deref()) => result.map(Json),
            () = context.ct.cancelled() => Err("Browser observation cancelled".into()),
            () = async {
                match deleted {
                    Some(deleted) => deleted.cancelled().await,
                    None => std::future::pending().await,
                }
            } => Err("Browser observation cancelled: session closed".into()),
        }
    }

    #[tool(
        description = "Move and click a referenced element once using the OS mouse. Requires an expected text change on another referenced element. Separately reports OS dispatch, received click, and confirmed result. Never automatically retry an uncertain click. Calibrate window geometry on the local evaluation page first.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn click_element(
        &self,
        Parameters(params): Parameters<ElementClickParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ClickResult>, String> {
        let browser = self.browser.as_ref().ok_or("Browser tools are disabled")?;
        let deleted = self.sessions.deleted(&context.extensions);
        Ok(Json(
            browser
                .click(&self.mouse, params, context.ct, deleted)
                .await,
        ))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for MouseServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")))
            .with_instructions("Local mouse control on the primary display. Read position to discover bounds. Mouse operations are serialized. OS input may affect the focused application; completion does not prove that application acted on it.")
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
