use std::sync::{Arc, Mutex};

use enigo::{Axis, Button, Coordinate, Direction, InputError, InputResult, Key, Keyboard, Mouse};

use crate::{input::Desktop, motion::Rect};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Move(i32, i32),
    Button(Button, Direction),
    Scroll(i32, Axis),
    Key(Key, Direction),
    Text(String),
}

pub(crate) struct FakeState {
    pub position: (i32, i32),
    pub display: (i32, i32),
    /// Overrides the desktop rectangle (default: the display anchored at the origin).
    pub desktop: Option<Rect>,
    /// Areas inside the desktop rectangle that are not on any monitor.
    pub gaps: Vec<Rect>,
    pub events: Vec<Event>,
    pub failures: Vec<Event>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            position: (100, 100),
            display: (1000, 800),
            desktop: None,
            gaps: vec![],
            events: vec![],
            failures: vec![],
        }
    }
}

pub(crate) struct FakeMouse {
    pub state: Arc<Mutex<FakeState>>,
    pub after_move: Option<Box<dyn FnMut() + Send>>,
}

impl FakeMouse {
    pub fn new() -> (Self, Arc<Mutex<FakeState>>) {
        let state = Arc::new(Mutex::new(FakeState::default()));
        (
            Self {
                state: state.clone(),
                after_move: None,
            },
            state,
        )
    }

    fn record(&self, event: Event) -> InputResult<()> {
        let mut state = self.state.lock().unwrap();
        state.events.push(event.clone());
        if let Some(index) = state.failures.iter().position(|failure| *failure == event) {
            state.failures.remove(index);
            return Err(InputError::Simulate("fake input failure"));
        }
        Ok(())
    }
}

impl Mouse for FakeMouse {
    fn button(&mut self, button: Button, direction: Direction) -> InputResult<()> {
        self.record(Event::Button(button, direction))
    }

    fn move_mouse(&mut self, x: i32, y: i32, coordinate: Coordinate) -> InputResult<()> {
        assert_eq!(coordinate, Coordinate::Abs);
        self.record(Event::Move(x, y))?;
        self.state.lock().unwrap().position = (x, y);
        if let Some(after_move) = &mut self.after_move {
            after_move();
        }
        Ok(())
    }

    fn scroll(&mut self, length: i32, axis: Axis) -> InputResult<()> {
        self.record(Event::Scroll(length, axis))
    }

    fn main_display(&self) -> InputResult<(i32, i32)> {
        Ok(self.state.lock().unwrap().display)
    }

    fn location(&self) -> InputResult<(i32, i32)> {
        Ok(self.state.lock().unwrap().position)
    }
}

impl Keyboard for FakeMouse {
    fn fast_text(&mut self, _text: &str) -> InputResult<Option<()>> {
        Ok(None)
    }

    fn text(&mut self, text: &str) -> InputResult<()> {
        self.record(Event::Text(text.into()))
    }

    fn key(&mut self, key: Key, direction: Direction) -> InputResult<()> {
        self.record(Event::Key(key, direction))
    }

    fn raw(&mut self, _scan: u16, _direction: Direction) -> InputResult<()> {
        Err(InputError::Simulate("raw keys are not used"))
    }
}

impl Desktop for FakeMouse {
    fn desktop(&self) -> InputResult<Rect> {
        let state = self.state.lock().unwrap();
        Ok(state
            .desktop
            .unwrap_or(Rect::at_origin(state.display.0, state.display.1)))
    }

    fn on_screen(&self, point: (i32, i32)) -> bool {
        let state = self.state.lock().unwrap();
        let desktop = state
            .desktop
            .unwrap_or(Rect::at_origin(state.display.0, state.display.1));
        desktop.contains(point) && !state.gaps.iter().any(|gap| gap.contains(point))
    }
}

#[cfg(windows)]
pub(crate) async fn assert_desktop_tools(
    client: &rmcp::service::RunningService<rmcp::RoleClient, ()>,
) {
    use rmcp::{model::CallToolRequestParams, serde_json::json};
    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<_> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "activate_window",
            "capture_window",
            "click_mouse",
            "get_mouse_position",
            "list_monitors",
            "list_windows",
            "move_mouse",
            "move_window_to_primary",
            "scroll_mouse"
        ]
    );
    assert!(tools.iter().all(|tool| tool.output_schema.is_some()));
    let result = client
        .call_tool(CallToolRequestParams::new("list_windows"))
        .await
        .unwrap();
    assert_eq!(result.structured_content, Some(json!({"windows":[]})));
    for name in ["activate_window", "capture_window"] {
        let result = client
            .call_tool(
                CallToolRequestParams::new(name)
                    .with_arguments(json!({"window_id":"stale"}).as_object().unwrap().clone()),
            )
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
    }
    let result = client
        .call_tool(
            CallToolRequestParams::new("move_window_to_primary")
                .with_arguments(json!({"window_id":"stale"}).as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
}
