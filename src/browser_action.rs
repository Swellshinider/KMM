use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rmcp::serde_json;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{
    browser::{
        Aim, BrowserAction, BrowserClient, FieldValue, Observation, Offsets, Tab, Viewport,
        same_page, validate_url,
    },
    desktop::DesktopService,
    input::{ClickState, Keystroke, MouseClient, MouseTransaction, Operation, Typed},
    native::ContentGeometry,
    server::ScrollAxis,
};

const ACTION_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a tab switch, address-bar focus, or typed value may take to show up in the browser.
const SETTLE: Duration = Duration::from_millis(1500);
const MAX_TEXT: usize = 1000;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObserveParams {
    #[schemars(length(max = 300))]
    pub query: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExpectedText {
    pub element_id: String,
    #[schemars(length(max = 300))]
    pub text: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ElementClickParams {
    pub window_id: String,
    pub tab_id: String,
    pub element_id: String,
    pub expect: ExpectedText,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SelectTabParams {
    pub window_id: String,
    pub tab_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NavigateParams {
    pub window_id: String,
    /// The current tab.
    pub tab_id: String,
    /// An `http://` or `https://` URL without whitespace.
    #[schemars(length(max = 2048))]
    pub url: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct FillFieldParams {
    pub window_id: String,
    pub tab_id: String,
    /// A text-like input or textarea from the latest observation.
    pub element_id: String,
    /// Replaces the field's content. Never echoed in results.
    #[schemars(length(max = 1000))]
    pub text: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScrollElementParams {
    pub window_id: String,
    pub tab_id: String,
    /// Scrolls the nearest scrollable ancestor of this element; omit to scroll the page.
    pub element_id: Option<String>,
    /// Wheel steps: positive scrolls down/right, negative up/left. Not zero.
    #[schemars(range(min = -100, max = 100))]
    pub amount: i32,
    #[serde(default)]
    pub axis: ScrollAxis,
}

#[derive(Default, Serialize, JsonSchema)]
pub(crate) struct Metrics {
    pub latency_ms: u64,
    pub calls_mcp: u64,
    pub calls_cdp: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preflight_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_ms: Option<u64>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ObservedBrowser {
    pub window_id: String,
    #[serde(flatten)]
    pub observation: Observation,
    pub metrics: Metrics,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandState {
    NotSent,
    Sent,
    Unknown,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EventState {
    Received,
    Unobserved,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResultState {
    Confirmed,
    Unconfirmed,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ClickResult {
    pub attempt_id: u64,
    pub command: CommandState,
    pub event: EventState,
    pub result: ResultState,
    pub movement: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub metrics: Metrics,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct SelectTabResult {
    pub attempt_id: u64,
    /// Whether the tab-switch keys were delivered.
    pub command: CommandState,
    pub result: ResultState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The focused tab after the last observation; earlier references of other tabs stay valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tab: Option<String>,
    pub tabs: Vec<Tab>,
    pub metrics: Metrics,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct NavigateResult {
    pub attempt_id: u64,
    /// Whether the address was committed with Enter. `unknown` if the address bar may hold typed text.
    pub command: CommandState,
    pub result: ResultState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tab: Option<String>,
    /// Address of the tab after navigation, without credentials, query or fragment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The new document; every earlier element reference is stale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    pub metrics: Metrics,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct FillResult {
    pub attempt_id: u64,
    /// Whether the text was typed. `unknown` after a partial or interrupted entry.
    pub command: CommandState,
    /// Whether the focusing click arrived.
    pub event: EventState,
    pub result: ResultState,
    pub movement: bool,
    /// Whether the field now holds exactly the requested text.
    pub value_matches: bool,
    /// Length of the field value in characters; its content is never returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub metrics: Metrics,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ScrollResult {
    pub attempt_id: u64,
    pub command: CommandState,
    /// Whether a trusted wheel event reached the scroll area.
    pub event: EventState,
    pub result: ResultState,
    pub movement: bool,
    /// Scroll offsets of the scrolled area before and after. Element bounds have changed; observe again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Offsets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Offsets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub metrics: Metrics,
}

#[derive(Clone)]
pub(crate) struct BrowserService {
    browser: BrowserClient,
    desktop: DesktopService,
    calibration: Arc<Mutex<Option<Calibration>>>,
    attempts: Arc<AtomicU64>,
}

struct Calibration {
    geometry: ContentGeometry,
    width: f64,
    height: f64,
    dpr: f64,
}

impl Calibration {
    fn matches(&self, geometry: ContentGeometry, viewport: &Viewport) -> bool {
        self.geometry == geometry
            && self.width == viewport.width
            && self.height == viewport.height
            && self.dpr == viewport.dpr
    }
}

/// How far keyboard or wheel input got. Conservative: anything that may have been delivered is
/// `Started`, never `None`.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum InputState {
    #[default]
    None,
    Started,
    Done,
}

impl InputState {
    fn command(self) -> CommandState {
        match self {
            Self::None => CommandState::NotSent,
            Self::Started => CommandState::Unknown,
            Self::Done => CommandState::Sent,
        }
    }
}

#[derive(Default)]
struct Progress {
    movement: bool,
    press_authorized: bool,
    click_received: bool,
    wheel_received: bool,
    confirmed: bool,
    input: InputState,
}

impl Progress {
    fn event(received: bool) -> EventState {
        if received {
            EventState::Received
        } else {
            EventState::Unobserved
        }
    }

    fn result(&self) -> ResultState {
        if self.confirmed {
            ResultState::Confirmed
        } else {
            ResultState::Unconfirmed
        }
    }
}

/// Everything one action learns before it ends, whether or not it succeeds.
struct Attempt {
    id: u64,
    began: Instant,
    browser: BrowserClient,
    progress: Progress,
    metrics: Metrics,
}

impl BrowserService {
    pub(crate) fn new(browser: BrowserClient, desktop: DesktopService) -> Self {
        Self {
            browser,
            desktop,
            calibration: Arc::new(Mutex::new(None)),
            attempts: Arc::new(AtomicU64::new(0)),
        }
    }

    fn attempt(&self) -> Attempt {
        Attempt {
            id: self.attempts.fetch_add(1, Ordering::Relaxed) + 1,
            began: Instant::now(),
            browser: self.browser.request_scope(),
            progress: Progress::default(),
            metrics: Metrics {
                calls_mcp: 1,
                ..Metrics::default()
            },
        }
    }

    pub(crate) async fn observe(&self, query: Option<&str>) -> Result<ObservedBrowser, String> {
        if query.is_some_and(|query| query.chars().count() > 300) {
            return Err("Query must be at most 300 characters".into());
        }
        let began = Instant::now();
        let browser = self.browser.request_scope();
        let target = self.desktop.browser_window(browser.pid().await).await?;
        let observation = tokio::time::timeout(ACTION_TIMEOUT, browser.observe(query))
            .await
            .map_err(|_| "Browser observation timed out".to_string())??;
        let bytes = serde_json::to_vec(&observation)
            .map_err(|_| "Cannot serialize browser observation")?
            .len();
        target.verify()?;
        Ok(ObservedBrowser {
            window_id: target.window_id,
            observation,
            metrics: Metrics {
                latency_ms: elapsed_ms(began),
                calls_mcp: 1,
                calls_cdp: browser.cdp_calls(),
                observation_bytes: Some(bytes),
                ..Metrics::default()
            },
        })
    }

    pub(crate) async fn click(
        &self,
        mouse: &MouseClient,
        params: ElementClickParams,
        cancelled: CancellationToken,
        session_deleted: Option<CancellationToken>,
    ) -> ClickResult {
        let mut attempt = self.attempt();
        let mut transaction = None;
        let run = async {
            if params.expect.text.chars().count() > 300 {
                return Err("Expected text must be at most 300 characters".into());
            }
            let tx = open(mouse, &cancelled, &mut transaction, &mut attempt).await?;
            self.perform_click(tx, &params, &mut attempt).await
        };
        let result = supervise(mouse, &cancelled, session_deleted, "the click", run).await;
        let state = transaction
            .as_ref()
            .map_or(ClickState::NotSent, MouseTransaction::click_state);
        let command = command_state(state, attempt.progress.press_authorized);
        drop(transaction);
        let metrics = attempt.close();
        let progress = &attempt.progress;
        ClickResult {
            attempt_id: attempt.id,
            command,
            event: Progress::event(progress.click_received),
            result: progress.result(),
            movement: progress.movement,
            reason: result.err(),
            metrics,
        }
    }

    /// Switches tabs with Ctrl+PageDown, one step at a time, until `tab_id` is focused.
    pub(crate) async fn select_tab(
        &self,
        mouse: &MouseClient,
        params: SelectTabParams,
        cancelled: CancellationToken,
        session_deleted: Option<CancellationToken>,
    ) -> SelectTabResult {
        let mut attempt = self.attempt();
        let mut transaction = None;
        let mut seen = (None, Vec::new());
        let run = async {
            let tx = open(mouse, &cancelled, &mut transaction, &mut attempt).await?;
            self.perform_select(tx, &params, &mut attempt, &mut seen)
                .await
        };
        let result = supervise(mouse, &cancelled, session_deleted, "the tab switch", run).await;
        drop(transaction);
        let metrics = attempt.close();
        let progress = &attempt.progress;
        SelectTabResult {
            attempt_id: attempt.id,
            command: progress.input.command(),
            result: progress.result(),
            reason: result.err(),
            current_tab: seen.0,
            tabs: seen.1,
            metrics,
        }
    }

    /// Types an `http(s)` address into the address bar and waits for a new document there.
    pub(crate) async fn navigate(
        &self,
        mouse: &MouseClient,
        params: NavigateParams,
        cancelled: CancellationToken,
        session_deleted: Option<CancellationToken>,
    ) -> NavigateResult {
        let mut attempt = self.attempt();
        let mut transaction = None;
        let mut landed = None;
        let run = async {
            validate_url(&params.url)?;
            let tx = open(mouse, &cancelled, &mut transaction, &mut attempt).await?;
            self.perform_navigate(tx, &params, &mut attempt, &mut landed)
                .await
        };
        let result = supervise(mouse, &cancelled, session_deleted, "the navigation", run).await;
        drop(transaction);
        let metrics = attempt.close();
        let progress = &attempt.progress;
        let (current_tab, url, document_id) = match landed {
            Some((tab, url, document)) => (Some(tab), Some(url), Some(document)),
            None => (None, None, None),
        };
        NavigateResult {
            attempt_id: attempt.id,
            command: progress.input.command(),
            result: progress.result(),
            reason: result.err(),
            current_tab,
            url,
            document_id,
            metrics,
        }
    }

    /// Clicks a text field, then replaces its content with OS keyboard input.
    pub(crate) async fn fill_field(
        &self,
        mouse: &MouseClient,
        params: FillFieldParams,
        cancelled: CancellationToken,
        session_deleted: Option<CancellationToken>,
    ) -> FillResult {
        let mut attempt = self.attempt();
        let mut transaction = None;
        let mut value = None;
        let run = async {
            if params.text.chars().count() > MAX_TEXT {
                return Err("Text must be at most 1000 characters".into());
            }
            if params.text.chars().any(char::is_control) {
                return Err("Text must not contain control characters".into());
            }
            let tx = open(mouse, &cancelled, &mut transaction, &mut attempt).await?;
            self.perform_fill(tx, &params, &mut attempt, &mut value)
                .await
        };
        let result = supervise(mouse, &cancelled, session_deleted, "the field entry", run).await;
        drop(transaction);
        let metrics = attempt.close();
        let progress = &attempt.progress;
        FillResult {
            attempt_id: attempt.id,
            command: progress.input.command(),
            event: Progress::event(progress.click_received),
            result: progress.result(),
            movement: progress.movement,
            value_matches: value.as_ref().is_some_and(|value| value.value_matches),
            length: value.map(|value| value.length),
            reason: result.err(),
            metrics,
        }
    }

    /// Moves over a scroll area and turns the wheel, then reports the offsets.
    pub(crate) async fn scroll_element(
        &self,
        mouse: &MouseClient,
        params: ScrollElementParams,
        cancelled: CancellationToken,
        session_deleted: Option<CancellationToken>,
    ) -> ScrollResult {
        let mut attempt = self.attempt();
        let mut transaction = None;
        let mut offsets = (None, None);
        let run = async {
            if params.amount == 0 || !(-100..=100).contains(&params.amount) {
                return Err("Scroll amount must be between -100 and 100 and not zero".into());
            }
            let tx = open(mouse, &cancelled, &mut transaction, &mut attempt).await?;
            self.perform_scroll(tx, &params, &mut attempt, &mut offsets)
                .await
        };
        let result = supervise(mouse, &cancelled, session_deleted, "the scroll", run).await;
        drop(transaction);
        let metrics = attempt.close();
        let progress = &attempt.progress;
        ScrollResult {
            attempt_id: attempt.id,
            command: progress.input.command(),
            event: Progress::event(progress.wheel_received),
            result: progress.result(),
            movement: progress.movement,
            before: offsets.0,
            after: offsets.1,
            reason: result.err(),
            metrics,
        }
    }

    /// Runs the shared preflight, calibration and move so the pointer rests on the armed target.
    async fn aim(
        &self,
        tx: &mut MouseTransaction,
        window_id: &str,
        tab_id: &str,
        aim: Aim<'_>,
        attempt: &mut Attempt,
    ) -> Result<(BrowserAction, ContentGeometry), String> {
        let preflight = Instant::now();
        let cursor = tx.execute(Operation::Position).await?;
        crate::motion::validate_position((cursor.x, cursor.y), cursor.desktop)?;
        let mut action = attempt.browser.prepare(tab_id, aim).await?;
        let target = self.desktop.resolve(window_id).await?;
        if target.pid != action.browser_pid {
            return Err("Selected window does not belong to the connected browser".into());
        }
        let geometry = tx.geometry(action.browser_pid, target).await?;
        geometry.validate_viewport(
            action.viewport.width,
            action.viewport.height,
            action.viewport.dpr,
        )?;
        attempt.metrics.preflight_ms = Some(elapsed_ms(preflight));
        let movement = Instant::now();
        let calibrated = self
            .calibration
            .lock()
            .await
            .as_ref()
            .is_some_and(|calibration| calibration.matches(geometry, &action.viewport));
        if !calibrated {
            if !action.local_evaluation {
                return Err(
                    "Calibrate this window geometry on the local KMM evaluation page first".into(),
                );
            }
            for (x, y) in [(0.2, 0.35), (0.75, 0.35), (0.5, 0.75)] {
                let point = (action.viewport.width * x, action.viewport.height * y);
                move_and_confirm(
                    tx,
                    &mut action,
                    geometry,
                    point,
                    false,
                    &mut attempt.progress,
                )
                .await?;
            }
            *self.calibration.lock().await = Some(Calibration {
                geometry,
                width: action.viewport.width,
                height: action.viewport.height,
                dpr: action.viewport.dpr,
            });
        }
        action.revalidate().await?;
        let point = action.point;
        move_and_confirm(
            tx,
            &mut action,
            geometry,
            point,
            true,
            &mut attempt.progress,
        )
        .await?;
        action.revalidate().await?;
        attempt.metrics.move_ms = Some(elapsed_ms(movement));
        Ok((action, geometry))
    }

    async fn perform_click(
        &self,
        tx: &mut MouseTransaction,
        params: &ElementClickParams,
        attempt: &mut Attempt,
    ) -> Result<(), String> {
        let aim = Aim::Click {
            target: &params.element_id,
            expected: &params.expect.element_id,
            text: &params.expect.text,
        };
        let (mut action, geometry) = self
            .aim(tx, &params.window_id, &params.tab_id, aim, attempt)
            .await?;
        action.begin_dispatch().await?;
        attempt.progress.press_authorized = true;
        tx.execute_guarded(Operation::Click(enigo::Button::Left), geometry)
            .await?;
        let verify = Instant::now();
        loop {
            let status = action.status().await?;
            attempt.progress.click_received |= status.click_received;
            attempt.progress.confirmed = attempt.progress.click_received && status.expected;
            attempt.metrics.verify_ms = Some(elapsed_ms(verify));
            if attempt.progress.confirmed {
                action.finish().await?;
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn perform_select(
        &self,
        tx: &mut MouseTransaction,
        params: &SelectTabParams,
        attempt: &mut Attempt,
        seen: &mut (Option<String>, Vec<Tab>),
    ) -> Result<(), String> {
        let preflight = Instant::now();
        let snapshot = attempt.browser.snapshot().await?;
        *seen = (Some(snapshot.current_tab.clone()), snapshot.tabs);
        if !seen.1.iter().any(|tab| tab.tab_id == params.tab_id) {
            return Err("Requested browser tab does not exist".into());
        }
        if snapshot.current_tab == params.tab_id {
            attempt.progress.confirmed = true;
            return Ok(());
        }
        let pid = attempt.browser.pid().await;
        let target = self.desktop.resolve(&params.window_id).await?;
        if target.pid != pid {
            return Err("Selected window does not belong to the connected browser".into());
        }
        attempt.metrics.preflight_ms = Some(elapsed_ms(preflight));
        let mut previous = snapshot.current_tab;
        let verify = Instant::now();
        // One full cycle reaches every tab, whatever order the strip has.
        for _ in 0..seen.1.len() {
            // Each tab can bring its own content window, so bind the keyboard guard again.
            let geometry = tx.geometry(pid, target.clone()).await?;
            send_keys(
                tx,
                &mut attempt.progress,
                Typed::Key(Keystroke::NextTab),
                geometry,
                true,
            )
            .await?;
            let browser = &attempt.browser;
            let from = &previous;
            let switched = wait_for(SETTLE, || async move {
                browser
                    .snapshot()
                    .await
                    .ok()
                    .filter(|snapshot| snapshot.current_tab != *from)
            })
            .await
            .ok_or("Browser did not switch tabs; the switch will not be retried")?;
            previous = switched.current_tab;
            *seen = (Some(previous.clone()), switched.tabs);
            attempt.metrics.verify_ms = Some(elapsed_ms(verify));
            if previous == params.tab_id {
                attempt.progress.confirmed = true;
                return Ok(());
            }
        }
        Err("Requested tab was not reached after one full cycle".into())
    }

    async fn perform_navigate(
        &self,
        tx: &mut MouseTransaction,
        params: &NavigateParams,
        attempt: &mut Attempt,
        landed: &mut Option<(String, String, String)>,
    ) -> Result<(), String> {
        let preflight = Instant::now();
        let before = attempt.browser.snapshot().await?;
        if before.current_tab != params.tab_id {
            return Err("Requested browser tab is not current".into());
        }
        let pid = attempt.browser.pid().await;
        let target = self.desktop.resolve(&params.window_id).await?;
        if target.pid != pid {
            return Err("Selected window does not belong to the connected browser".into());
        }
        let geometry = tx.geometry(pid, target).await?;
        attempt.metrics.preflight_ms = Some(elapsed_ms(preflight));
        send_keys(
            tx,
            &mut attempt.progress,
            Typed::Key(Keystroke::FocusAddressBar),
            geometry,
            false,
        )
        .await?;
        // Typing without the address bar focused would put the URL into the page.
        let browser = &attempt.browser;
        let tab_id = &params.tab_id;
        let focused_away = wait_for(SETTLE, || async move {
            matches!(browser.tab_has_focus(tab_id).await, Ok(false)).then_some(())
        })
        .await;
        if focused_away.is_none() {
            return Err("Address bar did not take focus; the URL was not typed".into());
        }
        let steps = [
            (Typed::Text(params.url.clone()), false),
            // Drops inline autocomplete so Enter commits exactly the typed address.
            (Typed::Key(Keystroke::Delete), false),
            (Typed::Key(Keystroke::Enter), true),
        ];
        for (input, last) in steps {
            send_keys(tx, &mut attempt.progress, input, geometry, last).await?;
        }
        let verify = Instant::now();
        let browser = &attempt.browser;
        let (url, old_document) = (&params.url, &before.document_id);
        let arrived = wait_for(ACTION_TIMEOUT, || async move {
            let snapshot = browser.snapshot().await.ok()?;
            let tab = snapshot
                .tabs
                .iter()
                .find(|tab| tab.tab_id == *tab_id && tab.current)?;
            (snapshot.document_id != *old_document && same_page(url, &tab.url)).then(|| {
                (
                    tab.tab_id.clone(),
                    tab.url.clone(),
                    snapshot.document_id.clone(),
                )
            })
        })
        .await;
        attempt.metrics.verify_ms = Some(elapsed_ms(verify));
        *landed = arrived;
        if landed.is_none() {
            return Err("The tab did not load a new document at the requested address; the navigation will not be retried".into());
        }
        attempt.progress.confirmed = true;
        Ok(())
    }

    async fn perform_fill(
        &self,
        tx: &mut MouseTransaction,
        params: &FillFieldParams,
        attempt: &mut Attempt,
        value: &mut Option<FieldValue>,
    ) -> Result<(), String> {
        let aim = Aim::Field {
            target: &params.element_id,
        };
        let (mut action, geometry) = self
            .aim(tx, &params.window_id, &params.tab_id, aim, attempt)
            .await?;
        action.begin_dispatch().await?;
        attempt.progress.press_authorized = true;
        tx.execute_guarded(Operation::Click(enigo::Button::Left), geometry)
            .await?;
        let verify = Instant::now();
        loop {
            let status = action.status().await?;
            attempt.progress.click_received |= status.click_received;
            if attempt.progress.click_received && status.focused {
                break;
            }
            if verify.elapsed() > SETTLE {
                return Err(
                    "The field did not receive the click or focus; nothing was typed".into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        send_keys(
            tx,
            &mut attempt.progress,
            Typed::Key(Keystroke::SelectAll),
            geometry,
            false,
        )
        .await?;
        let entry = if params.text.is_empty() {
            Typed::Key(Keystroke::Delete)
        } else {
            Typed::Text(params.text.clone())
        };
        send_keys(tx, &mut attempt.progress, entry, geometry, true).await?;
        // The browser applies queued key events asynchronously, so give the value time to settle.
        let settle = Instant::now();
        loop {
            let current = action.field_value(&params.text).await?;
            let matched = current.value_matches;
            *value = Some(current);
            if matched || settle.elapsed() > Duration::from_millis(500) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        attempt.metrics.verify_ms = Some(elapsed_ms(verify));
        attempt.progress.confirmed = value.as_ref().is_some_and(|value| value.value_matches);
        action.finish().await?;
        if attempt.progress.confirmed {
            Ok(())
        } else {
            Err(
                "The field value does not match the requested text; entry will not be retried"
                    .into(),
            )
        }
    }

    async fn perform_scroll(
        &self,
        tx: &mut MouseTransaction,
        params: &ScrollElementParams,
        attempt: &mut Attempt,
        offsets: &mut (Option<Offsets>, Option<Offsets>),
    ) -> Result<(), String> {
        let horizontal = matches!(params.axis, ScrollAxis::Horizontal);
        let aim = Aim::Scroll {
            element: params.element_id.as_deref(),
            horizontal,
        };
        let (mut action, geometry) = self
            .aim(tx, &params.window_id, &params.tab_id, aim, attempt)
            .await?;
        let before = action
            .scroll_before
            .ok_or("Browser did not report the scroll position")?;
        offsets.0 = Some(before);
        let (position, furthest) = if horizontal {
            (before.left, before.max_left)
        } else {
            (before.top, before.max_top)
        };
        if (params.amount > 0 && position >= furthest - 1.0)
            || (params.amount < 0 && position <= 0.0)
        {
            return Err(
                "Already at the scroll limit in that direction; nothing was scrolled".into(),
            );
        }
        action.begin_dispatch().await?;
        attempt.progress.input = InputState::Started;
        let axis = if horizontal {
            enigo::Axis::Horizontal
        } else {
            enigo::Axis::Vertical
        };
        tx.execute_guarded(
            Operation::Scroll {
                amount: params.amount,
                axis,
            },
            geometry,
        )
        .await?;
        attempt.progress.input = InputState::Done;
        let verify = Instant::now();
        let mut last = before;
        let mut quiet_since = Instant::now();
        loop {
            let status = action.status().await?;
            attempt.progress.wheel_received |= status.wheel_received;
            let now = status
                .scroll
                .ok_or("Browser did not report the scroll position")?;
            if now != last {
                last = now;
                quiet_since = Instant::now();
            }
            offsets.1 = Some(last);
            attempt.metrics.verify_ms = Some(elapsed_ms(verify));
            // Smooth scrolling keeps moving after the wheel input ends, so wait for it to rest.
            if attempt.progress.wheel_received
                && quiet_since.elapsed() >= Duration::from_millis(150)
            {
                break;
            }
            if verify.elapsed() > SETTLE {
                return Err("Browser did not receive the wheel input".into());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        attempt.progress.confirmed = (last.left, last.top) != (before.left, before.top);
        action.finish().await?;
        if attempt.progress.confirmed {
            Ok(())
        } else {
            Err("The scroll offset did not change; the scroll will not be retried".into())
        }
    }
}

impl Attempt {
    /// Stamps the final timings; call once, after the action ended.
    fn close(&mut self) -> Metrics {
        let mut metrics = std::mem::take(&mut self.metrics);
        metrics.latency_ms = elapsed_ms(self.began);
        metrics.calls_mcp = 1;
        metrics.calls_cdp = self.browser.cdp_calls();
        metrics
    }
}

/// Takes the input lease and records how long it queued.
async fn open<'a>(
    mouse: &MouseClient,
    cancelled: &CancellationToken,
    slot: &'a mut Option<MouseTransaction>,
    attempt: &mut Attempt,
) -> Result<&'a mut MouseTransaction, String> {
    let transaction = mouse.transaction(cancelled.child_token()).await?;
    attempt.metrics.queue_ms = Some(elapsed_ms(attempt.began));
    Ok(slot.insert(transaction))
}

/// Stops `run` on cancellation, Ctrl+Alt+F9, session deletion or the deadline; dropping it
/// drops the input lease, which stops pending input.
async fn supervise(
    mouse: &MouseClient,
    cancelled: &CancellationToken,
    session_deleted: Option<CancellationToken>,
    what: &str,
    run: impl Future<Output = Result<(), String>>,
) -> Result<(), String> {
    let shutdown = mouse.shutdown_token();
    tokio::select! {
        biased;
        () = cancelled.cancelled() => Err("Browser action cancelled".into()),
        () = shutdown.cancelled() => Err("Input stopped; restart KMM to resume".into()),
        () = async {
            match session_deleted {
                Some(deleted) => deleted.cancelled().await,
                None => std::future::pending().await,
            }
        } => Err("Browser action cancelled: session closed".into()),
        result = tokio::time::timeout(ACTION_TIMEOUT, run) => match result {
            Ok(result) => result,
            Err(_) => Err(format!("Browser action timed out; {what} will not be retried")),
        },
    }
}

/// Polls `check` every 50 ms until it returns a value or `limit` passes.
async fn wait_for<T, F, Fut>(limit: Duration, mut check: F) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let began = Instant::now();
    loop {
        if let Some(found) = check().await {
            return Some(found);
        }
        if began.elapsed() >= limit {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Marks input as started before sending, because a failure may still have delivered keys.
async fn send_keys(
    tx: &mut MouseTransaction,
    progress: &mut Progress,
    input: Typed,
    geometry: ContentGeometry,
    last: bool,
) -> Result<(), String> {
    progress.input = InputState::Started;
    tx.type_guarded(input, geometry).await?;
    if last {
        progress.input = InputState::Done;
    }
    Ok(())
}

fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn command_state(state: ClickState, authorized: bool) -> CommandState {
    match state {
        ClickState::Sent => CommandState::Sent,
        ClickState::Unknown => CommandState::Unknown,
        // Inner cancellation can return before the worker acknowledges whether it pressed.
        ClickState::NotSent if authorized => CommandState::Unknown,
        ClickState::NotSent => CommandState::NotSent,
    }
}

async fn move_and_confirm(
    tx: &mut MouseTransaction,
    action: &mut BrowserAction,
    geometry: ContentGeometry,
    point: (f64, f64),
    require_target: bool,
    progress: &mut Progress,
) -> Result<(), String> {
    let (x, y) = geometry.point(point.0, point.1, action.viewport.dpr)?;
    progress.movement = true;
    let actual = tx
        .execute_guarded(
            Operation::Move {
                x,
                y,
                duration_ms: None,
            },
            geometry,
        )
        .await?;
    if (i64::from(actual.x) - i64::from(x)).abs() > 2
        || (i64::from(actual.y) - i64::from(y)).abs() > 2
    {
        return Err("Observed native cursor did not reach the requested point".into());
    }
    tokio::time::timeout(Duration::from_millis(300), async {
        loop {
            if let Some(sample) = action.pointer().await? {
                let received = geometry.point(sample.x, sample.y, action.viewport.dpr)?;
                if sample.time_stamp.is_finite()
                    && near(received, (actual.x, actual.y))
                    && (!require_target || sample.target_matches)
                {
                    return Ok::<(), String>(());
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| "Browser did not confirm pointer coordinates; no click sent".to_string())?
}

fn near(actual: (i32, i32), expected: (i32, i32)) -> bool {
    (i64::from(actual.0) - i64::from(expected.0)).abs() <= 2
        && (i64::from(actual.1) - i64::from(expected.1)).abs() <= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_authorization_is_uncertain_and_never_claims_not_sent() {
        assert_eq!(
            command_state(ClickState::NotSent, true),
            CommandState::Unknown
        );
        assert_eq!(
            command_state(ClickState::NotSent, false),
            CommandState::NotSent
        );
        assert_eq!(command_state(ClickState::Sent, true), CommandState::Sent);
        assert_eq!(
            command_state(ClickState::Unknown, true),
            CommandState::Unknown
        );
    }

    #[test]
    fn pointer_tolerance_is_physical_and_does_not_overflow() {
        assert!(near((102, 198), (100, 200)));
        assert!(!near((103, 200), (100, 200)));
        assert!(!near((i32::MIN, 0), (i32::MAX, 0)));
    }

    #[test]
    fn started_input_is_uncertain_and_only_done_input_is_sent() {
        assert_eq!(InputState::None.command(), CommandState::NotSent);
        assert_eq!(InputState::Started.command(), CommandState::Unknown);
        assert_eq!(InputState::Done.command(), CommandState::Sent);
    }

    #[tokio::test]
    async fn wait_for_returns_the_first_value_and_gives_up_at_the_limit() {
        let mut calls = 0;
        let found = wait_for(Duration::from_secs(1), || {
            calls += 1;
            let ready = calls == 3;
            async move { ready.then_some(calls) }
        })
        .await;
        assert_eq!(found, Some(3));
        let missing: Option<()> = wait_for(Duration::from_millis(120), || async { None }).await;
        assert_eq!(missing, None);
    }
}
