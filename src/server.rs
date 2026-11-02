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
    BrowserService, ClickResult, ElementClickParams, FillFieldParams, FillResult, NavigateParams,
    NavigateResult, ObserveParams, ObservedBrowser, ScrollElementParams, ScrollResult,
    SelectTabParams, SelectTabResult,
};
#[cfg(windows)]
use crate::{
    capture::{CaptureMetadata, CaptureService, Region},
    desktop::{DesktopService, MonitorList, WindowInfo, WindowList},
};

#[cfg(windows)]
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WindowParams {
    window_id: String,
}

#[cfg(windows)]
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CaptureParams {
    window_id: String,
    region: Option<Region>,
}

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
    /// Desktop x in physical pixels; negative when a monitor lies left of the primary.
    pub x: i32,
    /// Desktop y in physical pixels; negative when a monitor lies above the primary.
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
pub(crate) enum ScrollAxis {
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
    #[cfg(windows)]
    desktop: Option<DesktopService>,
    #[cfg(windows)]
    capture: CaptureService,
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
            #[cfg(windows)]
            desktop: None,
            #[cfg(windows)]
            capture: CaptureService::new(),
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
        description = "Read cursor coordinates in native pixel units, the primary display's width/height, and `desktop`, the rectangle of all monitors. Coordinates are negative on monitors left of or above the primary.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_mouse_position(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<Position>, String> {
        self.run(Operation::Position, context).await.map(Json)
    }

    #[tool(
        description = "Move smoothly along a curved path to absolute desktop coordinates on any monitor (see `desktop` from get_mouse_position; points in gaps between monitors are rejected). Duration is 100–5000 ms when specified; default is distance-based.",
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
        description = "Click once at the current cursor position. Button defaults to left. This may activate or modify the application under the cursor.",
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
        description = "Scroll at the current cursor position by -100 to 100 wheel steps. Positive means down/right; negative means up/left. Axis defaults to vertical.",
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
#[tool_router(router = desktop_tool_router)]
impl MouseServer {
    pub(crate) fn with_desktop(mut self, desktop: Option<DesktopService>) -> Self {
        if desktop.is_some() {
            self.tool_router += Self::desktop_tool_router();
        }
        self.desktop = desktop;
        self
    }

    async fn desktop_request<T>(
        &self,
        context: RequestContext<RoleServer>,
        request: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let deleted = self.sessions.deleted(&context.extensions);
        tokio::select! {
            biased;
            () = context.ct.cancelled() => Err("Desktop request cancelled".into()),
            () = async {
                match deleted {
                    Some(deleted) => deleted.cancelled().await,
                    None => std::future::pending().await,
                }
            } => Err("Desktop request cancelled: session closed".into()),
            result = request => result,
        }
    }

    #[tool(
        description = "List visible top-level application windows, including minimized windows, with opaque references, process, bounds, monitor, DPI and focus. References expire when the window closes; never substitute by title.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_windows(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<WindowList>, String> {
        let desktop = self.desktop.as_ref().ok_or("Desktop tools are disabled")?;
        self.desktop_request(context, desktop.list())
            .await
            .map(Json)
    }

    #[tool(
        description = "List monitors with bounds, work area, primary flag, DPI and scale, plus the virtual desktop rectangle. Monitor names match the `monitor` field of list_windows. Use to place windows and plan cross-monitor movement.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_monitors(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<MonitorList>, String> {
        let desktop = self.desktop.as_ref().ok_or("Desktop tools are disabled")?;
        self.desktop_request(context, desktop.monitors())
            .await
            .map(Json)
    }

    #[tool(
        description = "Restore and attempt to activate an explicitly referenced window. Success requires that exact window to become foreground. Windows may refuse activation; never assume focus from a request alone.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn activate_window(
        &self,
        Parameters(params): Parameters<WindowParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<WindowInfo>, String> {
        let desktop = self.desktop.as_ref().ok_or("Desktop tools are disabled")?;
        let cancelled = context.ct.child_token();
        self.desktop_request(context, async {
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                let target = desktop.resolve(&params.window_id).await?;
                let mut tx = self.mouse.transaction(cancelled).await?;
                tx.activate(target).await.map(Json)
            })
            .await
            .map_err(|_| "Window activation timed out, including input queue wait".to_string())?
        })
        .await
    }

    #[tool(
        description = "Capture a referenced window that lies wholly on one monitor (single_monitor), including covered content, without changing focus. Optional region is in physical pixels relative to the window. Returns PNG plus timing and coordinate mapping; an image is not proof of focus or click safety. Minimized or unavailable targets fail.",
        output_schema = rmcp::handler::server::tool::schema_for_output::<CaptureMetadata>(),
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn capture_window(
        &self,
        Parameters(params): Parameters<CaptureParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResult, String> {
        let desktop = self.desktop.as_ref().ok_or("Desktop tools are disabled")?;
        let cancelled = context.ct.child_token();
        self.desktop_request(context, async {
            let target = desktop.resolve(&params.window_id).await?;
            let captured = self
                .capture
                .capture(target, params.region, cancelled)
                .await?;
            let metadata = rmcp::serde_json::to_value(&captured.metadata)
                .map_err(|_| "Cannot serialize screenshot metadata")?;
            let text = rmcp::model::ContentBlock::json(&metadata)
                .map_err(|_| "Cannot serialize screenshot metadata")?;
            let mut result = rmcp::model::CallToolResult::success(vec![
                text,
                rmcp::model::ContentBlock::image(captured.image_base64, "image/png"),
            ]);
            result.structured_content = Some(metadata);
            Ok(result)
        })
        .await
    }

    #[tool(
        description = "Restore and move an explicitly referenced window wholly onto the primary display, without clicking or resizing it. Use when single_monitor is false because the window spans monitors. Returns verified current bounds; a DPI transition or timeout requires inspecting them again.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn move_window_to_primary(
        &self,
        Parameters(params): Parameters<WindowParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<WindowInfo>, String> {
        let desktop = self.desktop.as_ref().ok_or("Desktop tools are disabled")?;
        let cancelled = context.ct.child_token();
        self.desktop_request(context, async {
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                let target = desktop.resolve(&params.window_id).await?;
                let mut tx = self.mouse.transaction(cancelled).await?;
                tx.move_window_to_primary(target).await.map(Json)
            })
            .await
            .map_err(|_| {
                "Window movement timed out, including input queue wait; inspect its current bounds"
                    .to_string()
            })?
        })
        .await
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
        description = "Observe the current tab of the dedicated Chrome/Edge window. Activate its window first. Returns its window_id and compact element references, roles, names and bounds. Optional query filters names/text; references expire on navigation or replacement.",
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
        description = "Move and click a referenced element once using the OS mouse in an explicitly referenced dedicated browser window. Activate it first. Requires an expected text change on another referenced element. Separately reports OS dispatch, received click, and confirmed result. Never automatically retry an uncertain click. Calibrate window geometry on the local evaluation page first.",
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

    #[tool(
        description = "Switch the dedicated browser window to another tab with Ctrl+PageDown, one step at a time, until the requested tab is focused. Activate the window first. Reports the tabs seen. Never automatically retry an uncertain switch; observe again afterwards.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn select_tab(
        &self,
        Parameters(params): Parameters<SelectTabParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SelectTabResult>, String> {
        let browser = self.browser.as_ref().ok_or("Browser tools are disabled")?;
        let deleted = self.sessions.deleted(&context.extensions);
        Ok(Json(
            browser
                .select_tab(&self.mouse, params, context.ct, deleted)
                .await,
        ))
    }

    #[tool(
        description = "Navigate the current tab of the dedicated browser window to an http:// or https:// URL by typing it into the address bar. Activate the window first. Confirmed only when the tab shows a new document at that address; all earlier element references then expire, so observe again. Never automatically retry an uncertain navigation.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn navigate(
        &self,
        Parameters(params): Parameters<NavigateParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<NavigateResult>, String> {
        let browser = self.browser.as_ref().ok_or("Browser tools are disabled")?;
        let deleted = self.sessions.deleted(&context.extensions);
        Ok(Json(
            browser
                .navigate(&self.mouse, params, context.ct, deleted)
                .await,
        ))
    }

    #[tool(
        description = "Click a referenced text field (text-like input or textarea) and replace its content with the given text using the OS keyboard. Activate the window first. The text is never returned or logged; the result reports only whether the value matches and its length. Never automatically retry an uncertain entry.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn fill_field(
        &self,
        Parameters(params): Parameters<FillFieldParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<FillResult>, String> {
        let browser = self.browser.as_ref().ok_or("Browser tools are disabled")?;
        let deleted = self.sessions.deleted(&context.extensions);
        Ok(Json(
            browser
                .fill_field(&self.mouse, params, context.ct, deleted)
                .await,
        ))
    }

    #[tool(
        description = "Scroll the nearest scrollable ancestor of a referenced element, or the page when no element is given, by -100 to 100 wheel steps (positive is down/right) using the OS mouse wheel. Activate the window first. Reports scroll offsets before and after; element bounds change, so observe again. Never automatically retry an uncertain scroll.",
        annotations(destructive_hint = true, open_world_hint = true)
    )]
    async fn scroll_element(
        &self,
        Parameters(params): Parameters<ScrollElementParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<ScrollResult>, String> {
        let browser = self.browser.as_ref().ok_or("Browser tools are disabled")?;
        let deleted = self.sessions.deleted(&context.extensions);
        Ok(Json(
            browser
                .scroll_element(&self.mouse, params, context.ct, deleted)
                .await,
        ))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for MouseServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")))
            .with_instructions("Local mouse control across all monitors. Read position to discover the desktop rectangle, whose origin may be negative. Mouse operations are serialized. OS input may affect the focused application; completion does not prove that application acted on it. When desktop tools are available, discover and activate the intended window before browser actions, pass its window_id explicitly, and treat screenshots as past observations rather than proof of focus.")
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
