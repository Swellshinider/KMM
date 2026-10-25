use std::{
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
    browser::{BrowserAction, BrowserClient, Observation, Viewport},
    desktop::DesktopService,
    input::{ClickState, MouseClient, MouseTransaction, Operation},
    native::ContentGeometry,
};

const ACTION_TIMEOUT: Duration = Duration::from_secs(10);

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

#[derive(Default)]
struct Progress {
    movement: bool,
    press_authorized: bool,
    click_received: bool,
    confirmed: bool,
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
        let began = Instant::now();
        let browser = self.browser.request_scope();
        let attempt_id = self.attempts.fetch_add(1, Ordering::Relaxed) + 1;
        let shutdown = mouse.shutdown_token();
        let mut progress = Progress::default();
        let mut metrics = Metrics {
            calls_mcp: 1,
            ..Metrics::default()
        };
        let mut transaction = None;
        let run = async {
            if params.expect.text.chars().count() > 300 {
                return Err("Expected text must be at most 300 characters".into());
            }
            transaction = Some(mouse.transaction(cancelled.child_token()).await?);
            metrics.queue_ms = Some(elapsed_ms(began));
            let tx = transaction.as_mut().unwrap();
            self.perform_click(&browser, tx, &params, &mut progress, &mut metrics)
                .await
        };
        let result = tokio::select! {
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
                Err(_) => Err("Browser action timed out; the click will not be retried".into()),
            },
        };
        let state = transaction
            .as_ref()
            .map_or(ClickState::NotSent, MouseTransaction::click_state);
        let command = command_state(state, progress.press_authorized);
        drop(transaction);
        metrics.latency_ms = elapsed_ms(began);
        metrics.calls_cdp = browser.cdp_calls();
        ClickResult {
            attempt_id,
            command,
            event: if progress.click_received {
                EventState::Received
            } else {
                EventState::Unobserved
            },
            result: if progress.confirmed {
                ResultState::Confirmed
            } else {
                ResultState::Unconfirmed
            },
            movement: progress.movement,
            reason: result.err(),
            metrics,
        }
    }

    async fn perform_click(
        &self,
        browser: &BrowserClient,
        tx: &mut MouseTransaction,
        params: &ElementClickParams,
        progress: &mut Progress,
        metrics: &mut Metrics,
    ) -> Result<(), String> {
        let preflight = Instant::now();
        let cursor = tx.execute(Operation::Position).await?;
        crate::motion::validate_position((cursor.x, cursor.y), (cursor.width, cursor.height))?;
        let mut action = browser
            .prepare(
                &params.tab_id,
                &params.element_id,
                &params.expect.element_id,
                &params.expect.text,
            )
            .await?;
        let target = self.desktop.resolve(&params.window_id).await?;
        if target.pid != action.browser_pid {
            return Err("Selected window does not belong to the connected browser".into());
        }
        let geometry = tx.geometry(action.browser_pid, target).await?;
        geometry.validate_viewport(
            action.viewport.width,
            action.viewport.height,
            action.viewport.dpr,
        )?;
        metrics.preflight_ms = Some(elapsed_ms(preflight));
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
                move_and_confirm(tx, &mut action, geometry, point, false, progress).await?;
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
        move_and_confirm(tx, &mut action, geometry, point, true, progress).await?;
        action.revalidate().await?;
        metrics.move_ms = Some(elapsed_ms(movement));
        action.begin_dispatch().await?;
        progress.press_authorized = true;
        tx.execute_guarded(Operation::Click(enigo::Button::Left), geometry)
            .await?;
        let verify = Instant::now();
        loop {
            let status = action.status().await?;
            progress.click_received |= status.click_received;
            progress.confirmed = progress.click_received && status.expected;
            metrics.verify_ms = Some(elapsed_ms(verify));
            if progress.confirmed {
                action.finish().await?;
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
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
}
