use std::sync::{Arc, Mutex};

use enigo::{Axis, Button, Coordinate, Direction, InputError, InputResult, Mouse};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Move(i32, i32),
    Button(Button, Direction),
    Scroll(i32, Axis),
}

pub(crate) struct FakeState {
    pub position: (i32, i32),
    pub display: (i32, i32),
    pub events: Vec<Event>,
    pub failures: Vec<Event>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            position: (100, 100),
            display: (1000, 800),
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
