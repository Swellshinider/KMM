use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use chromiumoxide::{
    Browser, Page,
    handler::HandlerConfig,
    types::{Command, Method, MethodId},
};
use futures_util::{StreamExt, future::join_all};
use rmcp::serde_json::{Value, json};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    task::JoinHandle,
};

const PAGE_HELPER: &str = include_str!("browser_page.js");
const WORLD: &str = "kmm-observation";
const GROUP: &str = "kmm-observation";
const FOCUSED: &str = "document.visibilityState === 'visible' && document.hasFocus()";

/// Uses chromiumoxide's connection lifecycle without its synthetic input helpers.
#[derive(Serialize)]
struct Rpc {
    #[serde(skip)]
    method: &'static str,
    #[serde(flatten)]
    params: Value,
}

impl Method for Rpc {
    fn identifier(&self) -> MethodId {
        Cow::Borrowed(self.method)
    }
}

impl Command for Rpc {
    type Response = Value;
}

#[derive(Clone)]
pub(crate) struct BrowserClient {
    state: Arc<Mutex<State>>,
    calls: Arc<AtomicU64>,
}

struct State {
    browser: Browser,
    handler: JoinHandle<()>,
    pid: u32,
    documents: HashMap<String, Document>,
    next_document: u64,
}

impl Drop for State {
    fn drop(&mut self) {
        self.handler.abort();
    }
}

struct Document {
    root: i64,
    context: i64,
    epoch: u64,
    exposed: HashMap<i64, String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq)]
pub(crate) struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub(crate) struct Viewport {
    pub width: f64,
    pub height: f64,
    pub dpr: f64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Tab {
    pub tab_id: String,
    pub title: String,
    pub url: String,
    pub current: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ObservedElement {
    pub element_id: String,
    pub role: String,
    pub name: String,
    pub text: String,
    pub disabled: bool,
    pub editable: bool,
    pub bounds: Bounds,
}

#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Observation {
    pub tabs: Vec<Tab>,
    pub current_tab: String,
    pub document_id: String,
    pub elements: Vec<ObservedElement>,
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
struct Inspection {
    bounds: Bounds,
    visible: bool,
    disabled: bool,
    editable: bool,
    text: String,
    truncated: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct PointerSample {
    pub x: f64,
    pub y: f64,
    pub time_stamp: f64,
    pub target_matches: bool,
}

/// Scroll position of an element in CSS pixels, with the furthest reachable position.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq)]
pub(crate) struct Offsets {
    pub left: f64,
    pub top: f64,
    pub max_left: f64,
    pub max_top: f64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ActionStatus {
    pub click_received: bool,
    pub expected: bool,
    pub focused: bool,
    pub wheel_received: bool,
    pub scroll: Option<Offsets>,
}

/// Whether a field holds the requested text; the text itself never leaves the page.
#[derive(Debug, Deserialize)]
pub(crate) struct FieldValue {
    pub value_matches: bool,
    pub length: usize,
}

/// What the page helper arms for one action.
pub(crate) enum Aim<'a> {
    Click {
        target: &'a str,
        expected: &'a str,
        text: &'a str,
    },
    Field {
        target: &'a str,
    },
    /// The nearest scrollable ancestor of `element`, or the page when there is none.
    Scroll {
        element: Option<&'a str>,
        horizontal: bool,
    },
}

pub(crate) struct Snapshot {
    pub tabs: Vec<Tab>,
    pub current_tab: String,
    pub document_id: String,
}

pub(crate) struct BrowserAction {
    _state: OwnedMutexGuard<State>,
    page: Page,
    context: i64,
    calls: Arc<AtomicU64>,
    pub browser_pid: u32,
    pub viewport: Viewport,
    pub point: (f64, f64),
    pub local_evaluation: bool,
    pub scroll_before: Option<Offsets>,
    finished: bool,
    action_id: u64,
}

impl BrowserClient {
    pub(crate) async fn pid(&self) -> u32 {
        self.state.lock().await.pid
    }

    pub(crate) async fn connect(port: u16) -> Result<Self, String> {
        if port == 0 {
            return Err("Browser CDP port must be between 1 and 65535".into());
        }
        let config = HandlerConfig {
            viewport: None,
            ignore_https_errors: false,
            request_timeout: Duration::from_secs(3),
            ..Default::default()
        };
        let (browser, mut handler) = tokio::time::timeout(Duration::from_secs(5), async {
            let websocket = discover(port).await?;
            Browser::connect_with_config(websocket, config)
                .await
                .map_err(|_| "Cannot connect to the browser CDP port on 127.0.0.1".to_string())
        })
        .await
        .map_err(|_| "Browser connection timed out".to_string())??;
        let handler = tokio::spawn(async move {
            while let Some(result) = handler.next().await {
                if result.is_err() {
                    break;
                }
            }
        });
        let calls = Arc::new(AtomicU64::new(0));
        let mut state = State {
            browser,
            handler,
            pid: 0,
            documents: HashMap::new(),
            next_document: 0,
        };
        let info = browser_rpc(
            &state.browser,
            &calls,
            "SystemInfo.getProcessInfo",
            json!({}),
        )
        .await?;
        let pids: Vec<_> = info["processInfo"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|process| process["type"] == "browser")
            .filter_map(|process| process["id"].as_f64())
            .filter(|pid| {
                pid.is_finite() && *pid > 0.0 && *pid <= f64::from(u32::MAX) && pid.fract() == 0.0
            })
            .map(|pid| pid as u32)
            .collect();
        if pids.len() != 1 {
            return Err("Cannot identify the dedicated browser process".into());
        }
        state.pid = pids[0];
        Ok(Self {
            state: Arc::new(Mutex::new(state)),
            calls,
        })
    }

    /// Counts explicit KMM CDP commands; chromiumoxide's connection setup is not included.
    pub(crate) fn cdp_calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    /// Shares the browser while attributing explicit commands to one MCP invocation.
    pub(crate) fn request_scope(&self) -> Self {
        Self {
            state: self.state.clone(),
            calls: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(crate) async fn observe(&self, query: Option<&str>) -> Result<Observation, String> {
        if query.is_some_and(|query| query.chars().count() > 300) {
            return Err("Observation query must be at most 300 characters".into());
        }
        let mut state = self.state.lock().await;
        let (tabs, current_tab, page, context) = current_page(&mut state, &self.calls).await?;
        let epoch = document(&mut state, &page, &current_tab, context, &self.calls).await?;
        let tree = page_rpc(&page, &self.calls, "Accessibility.getFullAXTree", json!({})).await?;
        let candidates = candidates(&tree, query);
        let mut truncated = candidates.len() > 50
            || tabs
                .iter()
                .any(|tab| tab.title.chars().count() == 160 || tab.url.chars().count() == 300);
        // shortcut: text-only queries inspect 50 candidates, add pagination when larger pages need coverage.
        let candidates: Vec<_> = candidates.into_iter().take(50).collect();
        let inspections = join_all(
            candidates
                .iter()
                .map(|(id, _, _)| inspect_node(&page, &self.calls, context, *id)),
        )
        .await;
        let mut elements = Vec::with_capacity(candidates.len());
        for ((backend, role, name), info) in candidates.into_iter().zip(inspections) {
            let Some(info) = info? else {
                continue;
            };
            if !info.visible {
                continue;
            }
            if !matches_query(&name, &info.text, query) {
                continue;
            }
            truncated |= name.chars().count() > 160 || info.truncated;
            let element_id = element_id(epoch, backend);
            if let Some(document) = state.documents.get_mut(&current_tab) {
                document.exposed.insert(backend, role.clone());
            }
            elements.push(ObservedElement {
                element_id,
                role,
                name: compact(&name, 160),
                text: info.text,
                disabled: info.disabled,
                editable: info.editable,
                bounds: info.bounds,
            });
        }
        page_rpc(
            &page,
            &self.calls,
            "Runtime.releaseObjectGroup",
            json!({"objectGroup":GROUP}),
        )
        .await?;
        Ok(Observation {
            tabs,
            current_tab,
            document_id: format!("d{epoch}"),
            elements,
            truncated,
        })
    }

    /// The focused tab and its document identity; every navigation or replacement changes `document_id`.
    pub(crate) async fn snapshot(&self) -> Result<Snapshot, String> {
        let mut state = self.state.lock().await;
        let (tabs, current_tab, page, context) = current_page(&mut state, &self.calls).await?;
        let epoch = document(&mut state, &page, &current_tab, context, &self.calls).await?;
        Ok(Snapshot {
            tabs,
            current_tab,
            document_id: format!("d{epoch}"),
        })
    }

    /// Whether the tab's page holds keyboard focus; false while the address bar has it.
    pub(crate) async fn tab_has_focus(&self, tab_id: &str) -> Result<bool, String> {
        let state = self.state.lock().await;
        let page = state
            .browser
            .get_page(tab_id.to_owned().into())
            .await
            .map_err(|_| "Browser page is not ready".to_string())?;
        let context = isolated_world(&page, &self.calls).await?;
        Ok(evaluate(&page, &self.calls, context, FOCUSED, false).await? == true)
    }

    pub(crate) async fn prepare(
        &self,
        tab_id: &str,
        aim: Aim<'_>,
    ) -> Result<BrowserAction, String> {
        let mut state = self.state.clone().lock_owned().await;
        let (_, current_tab, page, context) = current_page(&mut state, &self.calls).await?;
        if tab_id != current_tab {
            return Err("Requested browser tab is not current".into());
        }
        let epoch = document(&mut state, &page, tab_id, context, &self.calls).await?;
        // The lock excludes live actions; clear a prepare abandoned during its browser-side promise.
        evaluate(
            &page,
            &self.calls,
            context,
            "globalThis.__kmm.finish()",
            false,
        )
        .await?;
        let doc = &state.documents[tab_id];
        let arm = |object: String, declaration: &str, arguments: Value| {
            json!({
                "objectId":object,"functionDeclaration":declaration,"arguments":arguments,
                "awaitPromise":true,"returnByValue":true,
            })
        };
        let result = match aim {
            Aim::Click {
                target,
                expected,
                text,
            } => {
                if text.chars().count() > 300 {
                    return Err("Expected text must be at most 300 characters".into());
                }
                let target = parse_element(target, epoch, &doc.exposed)?;
                let expected = parse_element(expected, epoch, &doc.exposed)?;
                if !is_interactive(&doc.exposed[&target]) {
                    return Err("Click target is not an interactive element".into());
                }
                let target = resolve(&page, &self.calls, context, target).await?;
                let expected = resolve(&page, &self.calls, context, expected).await?;
                let params = arm(
                    target,
                    "function(expected,text){return globalThis.__kmm.arm(this,expected,text)}",
                    json!([{"objectId":expected},{"value":text}]),
                );
                page_rpc(&page, &self.calls, "Runtime.callFunctionOn", params).await?
            }
            Aim::Field { target } => {
                let target = parse_element(target, epoch, &doc.exposed)?;
                if !matches!(
                    doc.exposed[&target].as_str(),
                    "textbox" | "searchbox" | "spinbutton"
                ) {
                    return Err("Target is not a text field".into());
                }
                let target = resolve(&page, &self.calls, context, target).await?;
                let params = arm(
                    target,
                    "function(){return globalThis.__kmm.arm(this,null,'','field')}",
                    json!([]),
                );
                page_rpc(&page, &self.calls, "Runtime.callFunctionOn", params).await?
            }
            Aim::Scroll {
                element: Some(element),
                horizontal,
            } => {
                let element = parse_element(element, epoch, &doc.exposed)?;
                let element = resolve(&page, &self.calls, context, element).await?;
                let axis = if horizontal { "horizontal" } else { "vertical" };
                let declaration = format!(
                    "function(){{return globalThis.__kmm.arm(this,null,'','scroll','{axis}')}}"
                );
                let params = arm(element, &declaration, json!([]));
                page_rpc(&page, &self.calls, "Runtime.callFunctionOn", params).await?
            }
            Aim::Scroll {
                element: None,
                horizontal,
            } => {
                let axis = if horizontal { "horizontal" } else { "vertical" };
                let expression = format!(
                    "globalThis.__kmm.arm(document.scrollingElement,null,'','scroll','{axis}')"
                );
                let params = json!({
                    "expression":expression,"contextId":context,
                    "awaitPromise":true,"returnByValue":true,
                });
                page_rpc(&page, &self.calls, "Runtime.evaluate", params).await?
            }
        };
        let initial = returned(result)?;
        let viewport: Viewport = decode(initial["viewport"].clone())?;
        if ![viewport.width, viewport.height, viewport.dpr]
            .into_iter()
            .all(|value| value.is_finite() && value > 0.0)
        {
            return Err("Invalid browser viewport".into());
        }
        let point = (
            initial["point"]["x"]
                .as_f64()
                .ok_or("Invalid target point")?,
            initial["point"]["y"]
                .as_f64()
                .ok_or("Invalid target point")?,
        );
        let browser_pid = state.pid;
        let action_id = initial["action_id"]
            .as_u64()
            .ok_or("Invalid browser action identifier")?;
        let scroll_before = match &initial["scroll"] {
            Value::Null => None,
            scroll => Some(decode(scroll.clone())?),
        };
        Ok(BrowserAction {
            _state: state,
            page,
            context,
            calls: self.calls.clone(),
            browser_pid,
            viewport,
            point,
            local_evaluation: initial["local_evaluation"] == true,
            scroll_before,
            finished: false,
            action_id,
        })
    }
}

impl BrowserAction {
    pub(crate) async fn revalidate(&self) -> Result<(), String> {
        self.evaluate(
            &format!("globalThis.__kmm.revalidate({})", self.action_id),
            true,
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn pointer(&self) -> Result<Option<PointerSample>, String> {
        let result = self.evaluate("globalThis.__kmm.pointer()", false).await?;
        if result.is_null() {
            Ok(None)
        } else {
            decode(result).map(Some)
        }
    }

    pub(crate) async fn begin_dispatch(&self) -> Result<(), String> {
        self.evaluate(
            &format!("globalThis.__kmm.beginDispatch({})", self.action_id),
            false,
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn status(&self) -> Result<ActionStatus, String> {
        decode(
            self.evaluate(
                &format!("globalThis.__kmm.status({})", self.action_id),
                false,
            )
            .await?,
        )
    }

    /// Compares the armed field with `text` inside the page and reports only match and length.
    pub(crate) async fn field_value(&self, text: &str) -> Result<FieldValue, String> {
        let text = rmcp::serde_json::to_string(text).map_err(|_| "Cannot encode field text")?;
        decode(
            self.evaluate(
                &format!("globalThis.__kmm.fieldValue({}, {text})", self.action_id),
                false,
            )
            .await?,
        )
    }

    pub(crate) async fn finish(&mut self) -> Result<(), String> {
        self.evaluate(
            &format!("globalThis.__kmm.finish({})", self.action_id),
            false,
        )
        .await?;
        page_rpc(
            &self.page,
            &self.calls,
            "Runtime.releaseObjectGroup",
            json!({"objectGroup":GROUP}),
        )
        .await?;
        self.finished = true;
        Ok(())
    }

    async fn evaluate(&self, expression: &str, await_promise: bool) -> Result<Value, String> {
        evaluate(
            &self.page,
            &self.calls,
            self.context,
            expression,
            await_promise,
        )
        .await
    }
}

impl Drop for BrowserAction {
    fn drop(&mut self) {
        if !self.finished
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let page = self.page.clone();
            let context = self.context;
            let calls = self.calls.clone();
            let action_id = self.action_id;
            runtime.spawn(async move {
                let _ = evaluate(
                    &page,
                    &calls,
                    context,
                    &format!("globalThis.__kmm.finish({action_id})"),
                    false,
                )
                .await;
            });
        }
    }
}

async fn current_page(
    state: &mut State,
    calls: &AtomicU64,
) -> Result<(Vec<Tab>, String, Page, i64), String> {
    let targets = browser_rpc(&state.browser, calls, "Target.getTargets", json!({})).await?;
    let infos = targets["targetInfos"]
        .as_array()
        .ok_or("Invalid browser target list")?;
    let mut windows = HashSet::new();
    let mut tabs = Vec::new();
    let mut active = Vec::new();
    let mut live_tabs = HashSet::new();
    for info in infos.iter().filter(|info| info["type"] == "page") {
        let tab_id = info["targetId"]
            .as_str()
            .ok_or("Invalid browser target")?
            .to_owned();
        live_tabs.insert(tab_id.clone());
        let window = browser_rpc(
            &state.browser,
            calls,
            "Browser.getWindowForTarget",
            json!({"targetId":tab_id}),
        )
        .await?;
        windows.insert(
            window["windowId"]
                .as_i64()
                .ok_or("Invalid browser window")?,
        );
        let page = state
            .browser
            .get_page(tab_id.clone().into())
            .await
            .map_err(|_| "Browser page is not ready".to_string())?;
        let context = isolated_world(&page, calls).await?;
        let focused = evaluate(&page, calls, context, FOCUSED, false).await? == true;
        tabs.push(Tab {
            tab_id: tab_id.clone(),
            title: compact(info["title"].as_str().unwrap_or(""), 160),
            url: compact(&display_url(info["url"].as_str().unwrap_or("")), 300),
            current: focused,
        });
        if focused {
            active.push((tab_id, page, context));
        }
    }
    if windows.len() != 1 {
        return Err("Use exactly one window in the dedicated browser profile".into());
    }
    if active.len() != 1 {
        return Err("Cannot identify one focused current browser tab".into());
    }
    state.documents.retain(|tab, _| live_tabs.contains(tab));
    let (tab_id, page, context) = active.pop().unwrap();
    Ok((tabs, tab_id, page, context))
}

async fn isolated_world(page: &Page, calls: &AtomicU64) -> Result<i64, String> {
    let tree = page_rpc(page, calls, "Page.getFrameTree", json!({})).await?;
    let frame = tree["frameTree"]["frame"]["id"]
        .as_str()
        .ok_or("Cannot identify main browser frame")?;
    let world = page_rpc(
        page,
        calls,
        "Page.createIsolatedWorld",
        json!({"frameId":frame,"worldName":WORLD}),
    )
    .await?;
    world["executionContextId"]
        .as_i64()
        .ok_or("Cannot create isolated browser observation world".into())
}

async fn document(
    state: &mut State,
    page: &Page,
    tab_id: &str,
    context: i64,
    calls: &AtomicU64,
) -> Result<u64, String> {
    let root = page_rpc(page, calls, "DOM.getDocument", json!({"depth":0})).await?;
    let root = root["root"]["backendNodeId"]
        .as_i64()
        .ok_or("Cannot identify browser document")?;
    evaluate(page, calls, context, PAGE_HELPER, false).await?;
    let stale = state
        .documents
        .get(tab_id)
        .is_none_or(|doc| doc.root != root || doc.context != context);
    if stale {
        state.next_document += 1;
        state.documents.insert(
            tab_id.to_owned(),
            Document {
                root,
                context,
                epoch: state.next_document,
                exposed: HashMap::new(),
            },
        );
    }
    Ok(state.documents[tab_id].epoch)
}

fn candidates(tree: &Value, query: Option<&str>) -> Vec<(i64, String, String)> {
    let mut seen = HashSet::new();
    let mut candidates: Vec<_> = tree["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            if node["ignored"] == true {
                return None;
            }
            let role = node["role"]["value"].as_str()?;
            if !is_interactive(role) && !matches!(role, "status" | "alert" | "progressbar") {
                return None;
            }
            let id = node["backendDOMNodeId"].as_i64()?;
            if !seen.insert(id) {
                return None;
            }
            let name = node["name"]["value"].as_str().unwrap_or("");
            Some((id, role.to_owned(), name.to_owned()))
        })
        .collect();
    if let Some(query) = query {
        let query = query.to_lowercase();
        candidates.sort_by_key(|(_, _, name)| !name.to_lowercase().contains(&query));
    }
    candidates
}

fn matches_query(name: &str, text: &str, query: Option<&str>) -> bool {
    query.is_none_or(|query| {
        let query = query.to_lowercase();
        name.to_lowercase().contains(&query) || text.to_lowercase().contains(&query)
    })
}

fn is_interactive(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "checkbox"
            | "radio"
            | "combobox"
            | "listbox"
            | "option"
            | "slider"
            | "spinbutton"
            | "switch"
            | "tab"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "treeitem"
    )
}

fn element_id(epoch: u64, backend: i64) -> String {
    format!("d{epoch}-e{backend}")
}

fn parse_element(id: &str, epoch: u64, exposed: &HashMap<i64, String>) -> Result<i64, String> {
    let backend = id
        .strip_prefix(&format!("d{epoch}-e"))
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|id| exposed.contains_key(id));
    backend.ok_or_else(|| "Element reference is stale or was not observed in this document".into())
}

fn compact(value: &str, length: usize) -> String {
    value.chars().take(length).collect()
}

/// Accepts only `http(s)` addresses without whitespace or control characters.
pub(crate) fn validate_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or("URL must start with http:// or https://")?;
    if url.chars().count() > 2048
        || rest.is_empty()
        || rest.starts_with('/')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("URL must be at most 2048 characters with a host and no whitespace".into());
    }
    Ok(())
}

/// Whether the tab's displayed address is the requested page: same scheme, host, port and path.
/// The query and fragment are not shown by `display_url`, so they are not compared.
pub(crate) fn same_page(requested: &str, shown: &str) -> bool {
    let normal = |url: &str| {
        let url = display_url(url);
        let url = url.trim_end_matches('/');
        // Scheme and host are case-insensitive; the path is not.
        match url.split_once("://").map(|(scheme, rest)| {
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            (
                scheme.to_lowercase(),
                authority.to_lowercase(),
                path.to_owned(),
            )
        }) {
            Some(parts) => parts,
            None => (String::new(), url.to_lowercase(), String::new()),
        }
    };
    normal(requested) == normal(shown)
}

fn display_url(value: &str) -> String {
    let value = value.split(['?', '#']).next().unwrap_or("");
    if let Some((scheme, rest)) = value.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let authority = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        if rest.contains('/') {
            format!("{scheme}://{authority}/{path}")
        } else {
            format!("{scheme}://{authority}")
        }
    } else {
        value.to_owned()
    }
}

async fn inspect_node(
    page: &Page,
    calls: &AtomicU64,
    context: i64,
    backend: i64,
) -> Result<Option<Inspection>, String> {
    let object = resolve(page, calls, context, backend).await?;
    let result = page_rpc(page, calls, "Runtime.callFunctionOn", json!({
        "objectId":object,"functionDeclaration":"function(){return globalThis.__kmm.inspect(this)}","returnByValue":true,
    })).await?;
    let value = returned(result)?;
    if value.is_null() {
        Ok(None)
    } else {
        decode(value).map(Some)
    }
}

async fn resolve(
    page: &Page,
    calls: &AtomicU64,
    context: i64,
    backend: i64,
) -> Result<String, String> {
    let result = page_rpc(
        page,
        calls,
        "DOM.resolveNode",
        json!({
            "backendNodeId":backend,"executionContextId":context,"objectGroup":GROUP,
        }),
    )
    .await?;
    result["object"]["objectId"]
        .as_str()
        .map(str::to_owned)
        .ok_or("Element is no longer available in the main document".into())
}

async fn evaluate(
    page: &Page,
    calls: &AtomicU64,
    context: i64,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    returned(page_rpc(page, calls, "Runtime.evaluate", json!({
        "expression":expression,"contextId":context,"returnByValue":true,"awaitPromise":await_promise,
    })).await?)
}

fn returned(value: Value) -> Result<Value, String> {
    if !value["exceptionDetails"].is_null() {
        // Return only our controlled helper errors, never arbitrary page exception text.
        let description = value["exceptionDetails"]["exception"]["description"]
            .as_str()
            .unwrap_or("");
        const ERRORS: &[&str] = &[
            "Browser document is not focused",
            "Pinch zoom and displaced visual viewports are unsupported",
            "Target is missing, hidden or disabled",
            "Expected element is stale",
            "Expected text is already present before the click",
            "Target is outside the viewport; scroll explicitly before clicking",
            "Target is obstructed",
            "Target or viewport is moving",
            "A browser action is already armed",
            "Browser action expired or document changed",
            "Target or viewport changed after preparation",
            "Target is not a fillable text field",
            "Nothing to scroll in that direction",
            "Scroll area is outside the viewport",
            "Another scrollable area is under the pointer",
        ];
        return Err(ERRORS
            .iter()
            .find(|error| description.starts_with(&format!("Error: {error}")))
            .map_or("Browser observation failed or document changed", |error| {
                *error
            })
            .into());
    }
    Ok(value["result"]["value"].clone())
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    rmcp::serde_json::from_value(value).map_err(|_| "Invalid browser observation response".into())
}

async fn discover(port: u16) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| "Cannot initialize browser discovery HTTP client")?;
    let mut response = client
        .get(format!("http://127.0.0.1:{port}/json/version"))
        .send()
        .await
        .map_err(|_| "Cannot reach the browser CDP port on 127.0.0.1")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("Browser discovery did not return HTTP 200; redirects are refused".into());
    }
    if response
        .content_length()
        .is_some_and(|length| length > 65_536)
    {
        return Err("Browser discovery response is too large".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Browser discovery read failed")?
    {
        if body.len() + chunk.len() > 65_536 {
            return Err("Browser discovery response is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    let value =
        rmcp::serde_json::from_slice(&body).map_err(|_| "Invalid browser discovery JSON")?;
    discovery_websocket(&value, port)
}

fn discovery_websocket(value: &Value, port: u16) -> Result<String, String> {
    let address = value["webSocketDebuggerUrl"]
        .as_str()
        .ok_or("Browser discovery has no WebSocket address")?;
    let prefix = format!("ws://127.0.0.1:{port}/devtools/browser/");
    let id = address
        .strip_prefix(&prefix)
        .ok_or("Browser debugging WebSocket must use the same 127.0.0.1 port")?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|character| character.is_ascii_alphanumeric() || character == b'-')
    {
        return Err("Invalid browser debugging WebSocket path".into());
    }
    Ok(address.to_owned())
}

async fn page_rpc(
    page: &Page,
    calls: &AtomicU64,
    method: &'static str,
    params: Value,
) -> Result<Value, String> {
    calls.fetch_add(1, Ordering::Relaxed);
    page.execute(Rpc { method, params })
        .await
        .map(|response| response.result)
        .map_err(|_| format!("Browser command {method} failed; no automatic retry"))
}

async fn browser_rpc(
    browser: &Browser,
    calls: &AtomicU64,
    method: &'static str,
    params: Value,
) -> Result<Value, String> {
    calls.fetch_add(1, Ordering::Relaxed);
    browser
        .execute(Rpc { method, params })
        .await
        .map(|response| response.result)
        .map_err(|_| format!("Browser command {method} failed; no automatic retry"))
}

#[cfg(test)]
#[path = "browser_tests.rs"]
mod tests;
