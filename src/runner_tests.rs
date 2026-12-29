use std::{collections::HashMap, path::Path};

use super::*;
use crate::{
    motion::Rect,
    schema::{CropSpec, parse_and_validate},
    test_support::{Event, FakeMouse},
    ui::UiElement,
};

struct FakeBackend {
    monitors: HashMap<u32, ResolvedRect>,
    apps: HashMap<String, ResolvedRect>,
    focused: std::sync::Mutex<Vec<String>>,
    /// Scripted `window_state` answers; the last one repeats.
    states: std::sync::Mutex<std::collections::VecDeque<WindowState>>,
    window_ops: std::sync::Mutex<Vec<(WindowOp, Option<[u32; 2]>)>>,
    /// Number of upcoming `focus_app` calls that fail with a denial.
    focus_denials: std::sync::Mutex<u32>,
    /// Successful `focus_app` calls allowed before every later one is denied.
    focus_budget: std::sync::Mutex<Option<usize>>,
    /// Number of upcoming `is_foreground` answers that are `false`.
    foreground_misses: std::sync::Mutex<u32>,
    /// When set, the window is one pixel further right each time it is resolved.
    drift: std::sync::Mutex<Option<i32>>,
    /// When set, `close` fails as if the window stayed open.
    close_refused: std::sync::Mutex<bool>,
}

impl FakeBackend {
    fn new() -> Self {
        let mut monitors = HashMap::new();
        monitors.insert(
            1,
            ResolvedRect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                label: "monitor:1".into(),
            },
        );
        monitors.insert(
            2,
            ResolvedRect {
                x: -1080,
                y: 0,
                width: 1080,
                height: 1920,
                label: "monitor:2".into(),
            },
        );
        let mut apps = HashMap::new();
        apps.insert(
            "1a04f2".into(),
            ResolvedRect {
                x: -980,
                y: 200,
                width: 800,
                height: 600,
                label: "app:1a04f2".into(),
            },
        );
        Self {
            monitors,
            apps,
            focused: std::sync::Mutex::new(Vec::new()),
            states: std::sync::Mutex::new([WindowState::Normal].into()),
            window_ops: std::sync::Mutex::new(Vec::new()),
            focus_denials: std::sync::Mutex::new(0),
            focus_budget: std::sync::Mutex::new(None),
            foreground_misses: std::sync::Mutex::new(0),
            drift: std::sync::Mutex::new(None),
            close_refused: std::sync::Mutex::new(false),
        }
    }

    fn script(&self, states: &[WindowState]) {
        *self.states.lock().unwrap() = states.iter().copied().collect();
    }
}

impl PlatformBackend for FakeBackend {
    fn terminal_text(&self, id: &str, _cancel: &CancelFlag) -> Result<Vec<String>, String> {
        Ok(vec![format!("PS> echo {id}   \r\n{id}\r\n\r\n")])
    }

    fn resolve_monitor(&self, id: u32) -> Result<ResolvedRect, String> {
        self.monitors
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("Monitor {id} not found"))
    }

    fn resolve_app(&self, id: &str) -> Result<ResolvedRect, String> {
        let mut rect = self
            .apps
            .get(id)
            .cloned()
            .ok_or_else(|| format!("Window {id} not found"))?;
        if let Some(offset) = self.drift.lock().unwrap().as_mut() {
            *offset += 1;
            rect.x += *offset;
        }
        Ok(rect)
    }

    fn focus_app(&self, id: &str, _cancel: &CancelFlag) -> Result<String, String> {
        let norm = normalize_app_id(id)?;
        if !self.apps.contains_key(&norm) {
            return Err(format!("Window {norm} not found"));
        }
        let mut denials = self.focus_denials.lock().unwrap();
        if *denials > 0 {
            *denials -= 1;
            return Err(FOCUS_DENIED.into());
        }
        let mut focused = self.focused.lock().unwrap();
        if self
            .focus_budget
            .lock()
            .unwrap()
            .is_some_and(|budget| focused.len() >= budget)
        {
            return Err(FOCUS_DENIED.into());
        }
        focused.push(norm.clone());
        Ok(norm)
    }

    fn window_state(&self, id: &str) -> Result<WindowState, String> {
        if !self.apps.contains_key(id) {
            return Err(format!("Window {id} not found"));
        }
        let mut states = self.states.lock().unwrap();
        Ok(if states.len() > 1 {
            states.pop_front().unwrap()
        } else {
            *states.front().unwrap()
        })
    }

    fn is_foreground(&self, id: &str) -> Result<bool, String> {
        let mut misses = self.foreground_misses.lock().unwrap();
        if *misses > 0 {
            *misses -= 1;
            return Ok(false);
        }
        Ok(self.apps.contains_key(id))
    }

    fn window_op(
        &self,
        id: &str,
        op: WindowOp,
        size: Option<[u32; 2]>,
        _cancel: &CancelFlag,
    ) -> Result<WindowState, String> {
        self.window_state(id)?;
        self.window_ops.lock().unwrap().push((op, size));
        if op == WindowOp::Close {
            return if *self.close_refused.lock().unwrap() {
                Err("Window stayed open".into())
            } else {
                Ok(WindowState::Closed)
            };
        }
        let result = match op {
            WindowOp::Minimize => WindowState::Minimized,
            WindowOp::Maximize => WindowState::Maximized,
            _ => WindowState::Normal,
        };
        self.script(&[result]);
        Ok(result)
    }

    fn ui_elements(&self, id: &str, _cancel: &CancelFlag) -> Result<Vec<UiElement>, String> {
        let rect = self.resolve_app(id)?;
        Ok(vec![UiElement {
            control_type: 50000,
            name: "Save".into(),
            bounds: Rect {
                x: rect.x + 100,
                y: rect.y + 40,
                width: 60,
                height: 20,
            },
            enabled: true,
            offscreen: false,
        }])
    }

    fn screenshot_app(
        &self,
        id: &str,
        output: &Path,
        _crop: Option<CropSpec>,
        _max_size: Option<u32>,
        full: bool,
        _cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        let rect = self.resolve_app(id)?;
        Ok(ScreenshotResult {
            output: output.display().to_string(),
            target: rect.label,
            width: rect.width,
            height: rect.height,
            map: full.then_some(CoordMap::view(rect.width, rect.height)),
        })
    }

    fn screenshot_monitor(
        &self,
        id: u32,
        output: &Path,
        _crop: Option<CropSpec>,
        _max_size: Option<u32>,
        full: bool,
        _cancel: &CancelFlag,
    ) -> Result<ScreenshotResult, String> {
        let rect = self.resolve_monitor(id)?;
        Ok(ScreenshotResult {
            output: output.display().to_string(),
            target: rect.label,
            width: rect.width,
            height: rect.height,
            map: full.then_some(CoordMap::view(rect.width, rect.height)),
        })
    }
}

fn setup() -> (
    Runner<FakeMouse, FakeBackend>,
    std::sync::Arc<std::sync::Mutex<crate::test_support::FakeState>>,
) {
    let (mouse, state) = FakeMouse::new();
    {
        let mut s = state.lock().unwrap();
        s.desktop = Some(Rect {
            x: -1080,
            y: 0,
            width: 3640,
            height: 1920,
        });
        s.position = (100, 100);
    }
    (
        Runner::new(InputEngine::new(mouse), FakeBackend::new()),
        state,
    )
}

#[test]
fn translates_monitor_and_app_relative_coordinates_to_virtual_desktop() {
    let (mut runner, state) = setup();
    let cancel = CancelFlag::new();

    // Monitor 2 origin is (-1080, 0), size 1080x1920, view 720x1280,
    // so the center of view pixel (100, 50) is physical (150, 75) -> (-930, 75).
    let move_mon2 = ActionSpec::Move {
        value: [100, 50],
        duration_ms: Some(100),
        mode: None,
        monitor: None,
        app: None,
        abs: None,
    };
    runner
        .run_action(
            &move_mon2,
            &Target::Monitor(2),
            ExecutionMode::Human,
            &cancel,
        )
        .unwrap();
    assert_eq!(state.lock().unwrap().position, (-930, 75));

    // App 1a04f2 origin is (-980, 200), so (10, 20) -> (-970, 220).
    let move_app = ActionSpec::Move {
        value: [10, 20],
        duration_ms: Some(100),
        mode: None,
        monitor: None,
        app: None,
        abs: None,
    };
    runner
        .run_action(
            &move_app,
            &Target::App("1a04f2".into()),
            ExecutionMode::Human,
            &cancel,
        )
        .unwrap();
    assert_eq!(state.lock().unwrap().position, (-970, 220));

    // Out-of-bounds relative to app (width 800) fails without moving.
    let bad = ActionSpec::Move {
        value: [800, 20],
        duration_ms: Some(100),
        mode: None,
        monitor: None,
        app: None,
        abs: None,
    };
    let err = runner
        .run_action(
            &bad,
            &Target::App("1a04f2".into()),
            ExecutionMode::Human,
            &cancel,
        )
        .unwrap_err();
    assert!(err.message.contains("outside app:1a04f2"));
    assert_eq!(state.lock().unwrap().position, (-970, 220));
}

fn run_json(
    runner: &mut Runner<FakeMouse, FakeBackend>,
    target: &Target,
    json: &str,
) -> Result<RunSummary, RunError> {
    let file = parse_and_validate(json).unwrap();
    runner.run_automation(&file, target, Some(0), None, &CancelFlag::new())
}

#[test]
fn points_and_cursor_use_the_default_screenshot_space_of_a_large_monitor() {
    let (mut runner, state) = setup();
    let json = r#"{ "automations": [{ "monitor": 1, "actions": [
        { "type": "drag", "from": [0, 0], "to": [1279, 719] }
    ] }] }"#;
    run_json(&mut runner, &Target::Abs, json).unwrap();
    assert!(state.lock().unwrap().events.contains(&Event::Move(1, 1)));
    assert_eq!(state.lock().unwrap().position, (2559, 1439));
    let monitor = Target::Monitor(1);
    let cursor = runner.cursor_in_target(&monitor).unwrap();
    assert_eq!(cursor, (1279, 719, 2559, 1439, "monitor:1".into()));

    // A physical coordinate is refused with the size the agent should be using.
    let err = runner.resolve_point([1280, 10], &monitor).unwrap_err();
    assert!(err.contains("1280x720 in screenshot pixels"), "{err}");
    assert_eq!(
        runner.resolve_point([1280, 10], &Target::Abs).unwrap(),
        (1280, 10, "abs".into())
    );

    state.lock().unwrap().position = (-1, 5);
    let cursor = runner.cursor_in_target(&monitor).unwrap();
    assert_eq!((cursor.0, cursor.1), (-1, 2));
}

#[test]
fn block_map_applies_to_its_block_only_and_must_fit_the_target() {
    let (mut runner, state) = setup();
    let json = r#"{ "automations": [
        { "monitor": 1, "map": "800x600:400x300+1000,200", "actions": [{ "type": "move", "value": [10, 20] }] },
        { "monitor": 1, "actions": [{ "type": "move", "value": [10, 20] }] }
    ] }"#;
    run_json(&mut runner, &Target::DefaultPrimary, json).unwrap();
    assert_eq!(
        state.lock().unwrap().events,
        [Event::Move(1021, 241), Event::Move(21, 41)]
    );

    // Impossible maps are refused before the first step; a window may still be resized by the
    // batch, so its fit is checked only at the point.
    let json = r#"{ "automations": [
        { "actions": [{ "type": "key", "value": "enter" }] },
        { "map": "800x600:800x600+2000,0", "actions": [{ "type": "click", "value": [10, 20] }] }
    ] }"#;
    for (target, expected, events) in [
        (Target::Abs, "automation[2]: A map cannot be used", 0),
        (Target::Monitor(1), "automation[2]: Map ", 0),
        (Target::App("1a04f2".into()), "step 2/2 (click): Map ", 1),
    ] {
        state.lock().unwrap().events.clear();
        let err = run_json(&mut runner, &target, json).unwrap_err();
        assert!(err.message.starts_with(expected), "{}", err.message);
        assert_eq!(state.lock().unwrap().events.len(), events);
    }
}

fn window_action(
    runner: &mut Runner<FakeMouse, FakeBackend>,
    op: WindowOp,
    size: Option<[u32; 2]>,
    slot: Option<SnapSlot>,
) -> Result<StepTrace, RunError> {
    let action = ActionSpec::Window {
        value: "1a04f2".into(),
        op,
        size,
        slot,
    };
    runner.run_action(
        &action,
        &Target::DefaultPrimary,
        ExecutionMode::Instant,
        &CancelFlag::new(),
    )
}

fn win_arrow_presses(
    state: &std::sync::Arc<std::sync::Mutex<crate::test_support::FakeState>>,
) -> usize {
    state
        .lock()
        .unwrap()
        .events
        .iter()
        .filter(|e| matches!(e, Event::Key(enigo::Key::Meta, enigo::Direction::Press)))
        .count()
}

#[test]
fn snap_walks_the_verified_path_focusing_before_each_key() {
    let (mut runner, state) = setup();
    // initial, after win+right, after win+up, final read
    runner.backend.script(&[
        WindowState::Normal,
        WindowState::Right,
        WindowState::TopRight,
    ]);
    let trace = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::TopRight)).unwrap();
    assert_eq!(trace.compact, "OK window 1a04f2 top-right");
    assert_eq!(win_arrow_presses(&state), 2);
    // one focus before each key plus one after docking
    assert_eq!(runner.backend.focused.lock().unwrap().len(), 3);
}

#[test]
fn snap_to_the_current_slot_sends_nothing_and_unsnap_of_normal_is_a_noop() {
    let (mut runner, state) = setup();
    runner.backend.script(&[WindowState::Left]);
    window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
    runner.backend.script(&[WindowState::Normal]);
    let trace = window_action(&mut runner, WindowOp::Unsnap, None, None).unwrap();
    assert_eq!(trace.compact, "OK window 1a04f2 normal");
    assert_eq!(win_arrow_presses(&state), 0);
    assert!(runner.backend.focused.lock().unwrap().is_empty());
}

#[test]
fn unsnap_uses_the_opposite_arrow_and_restores_minimized_windows_first() {
    let (mut runner, state) = setup();
    // minimized -> (restore op returns Normal) -> goal Normal needs no keys
    runner.backend.script(&[WindowState::Minimized]);
    window_action(&mut runner, WindowOp::Unsnap, None, None).unwrap();
    assert_eq!(
        runner.backend.window_ops.lock().unwrap().as_slice(),
        &[(WindowOp::Restore, None)]
    );
    assert_eq!(win_arrow_presses(&state), 0);

    runner
        .backend
        .script(&[WindowState::Left, WindowState::Normal]);
    window_action(&mut runner, WindowOp::Unsnap, None, None).unwrap();
    assert_eq!(win_arrow_presses(&state), 1);
}

#[test]
fn denied_focus_is_retried_up_to_five_attempts_but_the_key_is_sent_once() {
    let (mut runner, state) = setup();
    runner
        .backend
        .script(&[WindowState::Normal, WindowState::Left]);
    *runner.backend.focus_denials.lock().unwrap() = 4;
    let trace = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
    assert_eq!(trace.compact, "OK window 1a04f2 left");
    assert_eq!(win_arrow_presses(&state), 1);

    let (mut runner, state) = setup();
    runner.backend.script(&[WindowState::Normal]);
    *runner.backend.focus_denials.lock().unwrap() = 9;
    let err = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap_err();
    assert!(err.message.contains("after 5 attempts"), "{}", err.message);
    assert_eq!(win_arrow_presses(&state), 0);
    assert_eq!(*runner.backend.focus_denials.lock().unwrap(), 4);
}

#[test]
fn focus_that_is_lost_right_after_it_succeeds_is_retried_before_the_key() {
    let (mut runner, state) = setup();
    runner
        .backend
        .script(&[WindowState::Normal, WindowState::Left]);
    *runner.backend.foreground_misses.lock().unwrap() = 2;
    window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
    assert_eq!(win_arrow_presses(&state), 1);
    // 3 focus attempts for the key + the final best-effort refocus
    assert_eq!(runner.backend.focused.lock().unwrap().len(), 4);
}

#[test]
fn snap_reports_when_the_foreground_could_not_be_restored() {
    let (mut runner, _state) = setup();
    runner
        .backend
        .script(&[WindowState::Normal, WindowState::Left]);
    *runner.backend.focus_budget.lock().unwrap() = Some(1);
    let trace = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap();
    assert_eq!(
        trace.compact,
        "OK window 1a04f2 left (not foreground; run focus before further input)"
    );
}

#[test]
fn snap_fails_when_the_final_state_is_not_the_goal() {
    let (mut runner, state) = setup();
    // the key's result is verified, then the window drifts back before the final read
    runner
        .backend
        .script(&[WindowState::Normal, WindowState::Left, WindowState::Normal]);
    let err = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap_err();
    assert!(
        err.message.contains("ended normal, expected left"),
        "{}",
        err.message
    );
    assert_eq!(win_arrow_presses(&state), 1);
}

#[test]
fn cancellation_during_snap_sends_no_key() {
    let (mut runner, state) = setup();
    runner.backend.script(&[WindowState::Normal]);
    let cancel = CancelFlag::new();
    cancel.cancel();
    let action = ActionSpec::Window {
        value: "1a04f2".into(),
        op: WindowOp::Snap,
        size: None,
        slot: Some(SnapSlot::Left),
    };
    let err = runner
        .run_action(
            &action,
            &Target::DefaultPrimary,
            ExecutionMode::Instant,
            &cancel,
        )
        .unwrap_err();
    assert!(err.cancelled, "{}", err.message);
    assert_eq!(win_arrow_presses(&state), 0);
}

#[test]
fn a_missing_window_is_not_retried() {
    let (mut runner, state) = setup();
    let action = ActionSpec::Window {
        value: "ffff".into(),
        op: WindowOp::Snap,
        size: None,
        slot: Some(SnapSlot::Left),
    };
    let err = runner
        .run_action(
            &action,
            &Target::DefaultPrimary,
            ExecutionMode::Instant,
            &CancelFlag::new(),
        )
        .unwrap_err();
    assert!(err.message.contains("not found"));
    assert_eq!(win_arrow_presses(&state), 0);
}

#[test]
fn snap_stops_after_a_failed_step_without_retrying() {
    let (mut runner, state) = setup();
    // start Normal, then the backend fails while verifying the first key's result.
    runner.backend.script(&[WindowState::Normal]);
    let err = window_action(&mut runner, WindowOp::Snap, None, Some(SnapSlot::Left)).unwrap_err();
    assert!(err.message.contains("expected left"), "{}", err.message);
    assert_eq!(win_arrow_presses(&state), 1);
}

#[test]
fn api_window_ops_pass_through_the_backend() {
    let (mut runner, _state) = setup();
    let trace = window_action(&mut runner, WindowOp::Resize, Some([800, 600]), None).unwrap();
    assert_eq!(trace.compact, "OK window 1a04f2 normal");
    let trace = window_action(&mut runner, WindowOp::Minimize, None, None).unwrap();
    assert_eq!(trace.compact, "OK window 1a04f2 minimized");
    assert_eq!(
        runner.backend.window_ops.lock().unwrap().as_slice(),
        &[
            (WindowOp::Resize, Some([800, 600])),
            (WindowOp::Minimize, None)
        ]
    );
}

#[test]
fn close_reports_closed_after_one_request_without_focus_or_input() {
    let (mut runner, state) = setup();
    let trace = window_action(&mut runner, WindowOp::Close, None, None).unwrap();
    assert_eq!(trace.compact, "OK window 1a04f2 closed");
    assert!(
        trace.verbose.contains("close -> closed"),
        "{}",
        trace.verbose
    );
    assert_eq!(
        runner.backend.window_ops.lock().unwrap().as_slice(),
        &[(WindowOp::Close, None)]
    );
    assert!(runner.backend.focused.lock().unwrap().is_empty());
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn a_window_that_stays_open_fails_the_batch_without_a_second_request() {
    let (mut runner, state) = setup();
    *runner.backend.close_refused.lock().unwrap() = true;
    let json = r#"{ "automations": [{ "actions": [
        { "type": "window", "value": "1a04f2", "op": "close" },
        { "type": "type", "value": "never-sent" }
    ] }] }"#;
    let err = run_json(&mut runner, &Target::DefaultPrimary, json).unwrap_err();
    assert!(
        err.message.starts_with("step 1/2 (window):"),
        "{}",
        err.message
    );
    assert_eq!(
        runner.backend.window_ops.lock().unwrap().as_slice(),
        &[(WindowOp::Close, None)]
    );
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn closing_an_unknown_window_sends_no_request() {
    let (mut runner, state) = setup();
    let json = r#"{ "automations": [{ "actions": [
        { "type": "window", "value": "ffff", "op": "close" }
    ] }] }"#;
    let err = run_json(&mut runner, &Target::DefaultPrimary, json).unwrap_err();
    assert!(err.message.contains("not found"), "{}", err.message);
    assert!(runner.backend.window_ops.lock().unwrap().is_empty());
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn batch_run_executes_multi_block_and_fails_fast_on_error() {
    let (mut runner, state) = setup();
    let json = r#"{
        "delay_ms": 0,
        "mode": "instant",
        "automations": [
            {
                "app": "1a04f2",
                "actions": [
                    { "type": "focus", "value": "1a04f2" },
                    { "type": "move-click", "value": [50, 60], "duration_ms": 100 },
                    { "type": "type", "value": "hi" }
                ]
            },
            {
                "monitor": 2,
                "actions": [
                    { "type": "click", "value": [9999, 10] },
                    { "type": "type", "value": "never-sent" }
                ]
            }
        ]
    }"#;
    let file = parse_and_validate(json).unwrap();
    let err = runner
        .run_automation(
            &file,
            &Target::DefaultPrimary,
            Some(0),
            None,
            &CancelFlag::new(),
        )
        .unwrap_err();
    assert!(err.message.starts_with("step 4/5 (click):"));
    assert!(!err.cancelled);
    let events = &state.lock().unwrap().events;
    assert!(events.contains(&Event::Text("h".into())));
    assert!(events.contains(&Event::Text("i".into())));
    assert!(!events.contains(&Event::Text("n".into())));
}

#[test]
fn failed_batch_keeps_completed_steps_and_defaults_to_instant() {
    let (mut runner, _) = setup();
    let file = parse_and_validate(
        r#"{ "delay_ms": 0, "automations": [{ "monitor": 1, "actions": [
            { "type": "move", "value": [300, 300] },
            { "type": "screenshot", "output": "shot.png" },
            { "type": "click", "value": [9999, 10] },
            { "type": "type", "value": "never-sent" }
        ] }] }"#,
    )
    .unwrap();
    let err = runner
        .run_automation(
            &file,
            &Target::DefaultPrimary,
            None,
            None,
            &CancelFlag::new(),
        )
        .unwrap_err();
    assert!(err.message.starts_with("step 3/4 (click):"));
    let partial = err.partial.unwrap();
    assert_eq!((partial.completed, partial.total), (2, 4));
    assert!(partial.steps[0].verbose.contains("mode=instant"));
    assert_eq!(partial.steps[1].compact, "OK shot.png 2560x1440");
}

#[test]
fn ui_action_output_survives_a_later_failure_and_is_clickable() {
    use crate::output::{OutputMode, format_run};
    let (mut runner, state) = setup();
    let json = r#"{ "automations": [{ "app": "1a04f2", "actions": [
        { "type": "ui", "value": "0x1A04F2", "find": "save" },
        { "type": "click", "value": [130, 50] },
        { "type": "focus", "value": "dead" }
    ] }] }"#;
    let err = run_json(&mut runner, &Target::DefaultPrimary, json).unwrap_err();
    let partial = err.partial.unwrap();
    assert_eq!(
        format_run(&partial, OutputMode::Compact).unwrap(),
        "Role|Name|At\nbutton|Save|130,50"
    );
    let verbose = format_run(&partial, OutputMode::Verbose).unwrap();
    assert!(verbose.contains("ui app:1a04f2\nRole|Name|At\nbutton|Save|130,50\n1 listed"));
    assert_eq!(state.lock().unwrap().position, (-980 + 130, 200 + 50));

    let missing = r#"{ "automations": [{ "actions": [{ "type": "ui", "value": "dead" }] }] }"#;
    let err = run_json(&mut runner, &Target::DefaultPrimary, missing).unwrap_err();
    assert!(err.message.contains("Window dead not found"));

    *runner.backend.drift.lock().unwrap() = Some(0);
    let err = run_json(&mut runner, &Target::DefaultPrimary, json).unwrap_err();
    assert!(err.message.contains("moved or resized"), "{}", err.message);
}

#[test]
fn cancelled_batch_keeps_completed_steps() {
    // Cancelled on the click's button release, so the click completes and the batch stops
    // before the next step (delay 0) or in the pause after it (delay 50).
    for (delay, message) in [(0, "step 3/3 (wait):"), (50, "after step 2/3 (click):")] {
        let (mouse, state) = FakeMouse::new();
        state.lock().unwrap().position = (100, 100);
        let cancel = CancelFlag::new();
        let mut mouse = mouse;
        let hook = cancel.clone();
        mouse.after_event = Some(Box::new(move |event| {
            if matches!(event, Event::Button(_, enigo::Direction::Release)) {
                hook.cancel();
            }
        }));
        let mut runner = Runner::new(InputEngine::new(mouse), FakeBackend::new());
        let file = parse_and_validate(
            r#"{ "automations": [{ "actions": [
                { "type": "screenshot", "output": "shot.png" },
                { "type": "click" },
                { "type": "wait", "value": 1 }
            ] }] }"#,
        )
        .unwrap();
        let err = runner
            .run_automation(&file, &Target::DefaultPrimary, Some(delay), None, &cancel)
            .unwrap_err();
        assert!(err.cancelled);
        assert!(err.message.starts_with(message), "{}", err.message);
        assert_eq!(
            err.partial.unwrap().steps[0].compact,
            "OK shot.png 2560x1440"
        );
    }
}

#[test]
fn mode_precedence_and_instant_mode_preserves_inter_action_delay() {
    let (mut runner, state) = setup();
    let json = r#"{
        "delay_ms": 40,
        "mode": "instant",
        "automations": [
            {
                "monitor": 1,
                "actions": [
                    { "type": "move", "value": [300, 300] },
                    { "type": "type", "value": "fast" }
                ]
            },
            {
                "monitor": 1,
                "mode": "human",
                "actions": [
                    { "type": "move", "value": [500, 500], "duration_ms": 100 },
                    { "type": "move", "value": [600, 600], "mode": "instant" }
                ]
            }
        ]
    }"#;
    let file = parse_and_validate(json).unwrap();
    let summary = runner
        .run_automation(
            &file,
            &Target::DefaultPrimary,
            None,
            Some(ExecutionMode::Human),
            &CancelFlag::new(),
        )
        .unwrap();
    assert_eq!(summary.completed, 4);
    assert!(summary.steps[0].verbose.contains("mode=instant"));
    assert!(summary.steps[1].verbose.contains("mode=instant"));
    assert!(summary.steps[2].verbose.contains("mode=human"));
    assert!(summary.steps[3].verbose.contains("mode=instant"));
    // 3 inter-action gaps of 40ms + 100ms human move => well over 180ms.
    assert!(
        summary.elapsed_ms >= 180,
        "expected inter-action delays to be preserved, got {}ms",
        summary.elapsed_ms
    );

    let events = state.lock().unwrap().events.clone();
    // Step 1 (instant move to 300,300, physical 601,601 on the 2560x1440 monitor) is the very first event.
    assert_eq!(events[0], Event::Move(601, 601));
    // Step 2 (instant type "fast") immediately follows with no typos/backspaces.
    assert_eq!(
        &events[1..5],
        &[
            Event::Text("f".into()),
            Event::Text("a".into()),
            Event::Text("s".into()),
            Event::Text("t".into()),
        ]
    );
    // Step 3 (human move to 500,500) produces multiple intermediate Move events,
    // and Step 4 (action-level instant override to 600,600) is a single trailing Move.
    let moves_after_type: Vec<(i32, i32)> = events[5..]
        .iter()
        .map(|e| match *e {
            Event::Move(x, y) => (x, y),
            ref other => panic!("expected Move, got {other:?}"),
        })
        .collect();
    assert!(moves_after_type.len() > 3);
    assert_eq!(moves_after_type[moves_after_type.len() - 2], (1001, 1001));
    assert_eq!(moves_after_type[moves_after_type.len() - 1], (1201, 1201));
}

#[test]
fn screenshot_action_normalizes_hex_app_id_and_validates_target_before_capture() {
    let (mut runner, _) = setup();
    let cancel = CancelFlag::new();

    // Explicit output with uppercase 0x-prefixed app ID normalizes to app:1a04f2.
    let action = ActionSpec::Screenshot {
        output: Some("explicit.png".into()),
        app: Some("0x1A04F2".into()),
        monitor: None,
        crop: None,
        max_size: None,
        full: false,
    };
    let trace = runner
        .run_action(
            &action,
            &Target::DefaultPrimary,
            ExecutionMode::Human,
            &cancel,
        )
        .unwrap();
    assert_eq!(trace.compact, "OK explicit.png 800x600");
    assert!(trace.verbose.contains("(app:1a04f2)"));

    // A non-default capture prints every flag needed to click on it.
    let json = r#"{ "automations": [{ "app": "0x1A04F2", "actions": [
        { "type": "screenshot", "output": "a.png", "full": true },
        { "type": "screenshot", "output": "b.png", "full": true, "monitor": 1 }
    ] }] }"#;
    let steps = run_json(&mut runner, &Target::DefaultPrimary, json)
        .unwrap()
        .steps;
    assert_eq!(
        steps[0].compact,
        "OK a.png 800x600 --app 1a04f2 --map 800x600:800x600+0,0"
    );
    assert!(steps[1].compact.contains(" --monitor 1 --map "));

    // Non-existent target fails fast even when output is omitted.
    let missing = ActionSpec::Screenshot {
        output: None,
        app: Some("deadbeef".into()),
        monitor: None,
        crop: None,
        max_size: None,
        full: false,
    };
    let err = runner
        .run_action(
            &missing,
            &Target::DefaultPrimary,
            ExecutionMode::Human,
            &cancel,
        )
        .unwrap_err();
    assert!(err.message.contains("Window deadbeef not found"));
}

#[test]
fn text_action_reports_the_pane_tail_and_appears_in_batch_output() {
    let (mut runner, _) = setup();
    let json = r#"{ "automations": [{ "actions": [
        { "type": "text", "value": "0x1A04F2", "lines": 1 },
        { "type": "text", "value": "1a04f2" }
    ] }] }"#;
    let summary = run_json(&mut runner, &Target::DefaultPrimary, json).unwrap();
    assert_eq!(
        crate::output::format_run(&summary, crate::output::OutputMode::Compact).unwrap(),
        "1a04f2\nPS> echo 1a04f2\n1a04f2\nOK 2/2 actions"
    );
}
