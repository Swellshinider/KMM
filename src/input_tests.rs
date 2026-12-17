use enigo::{Axis, Button, Direction, Key};

use super::*;
use crate::{
    motion::Rect,
    test_support::{Event, FakeMouse},
};

#[test]
fn move_reaches_target_and_validates_negative_and_gapped_desktops() {
    let (mouse, state) = FakeMouse::new();
    {
        let mut s = state.lock().unwrap();
        s.desktop = Some(Rect {
            x: -1080,
            y: 0,
            width: 3640,
            height: 1920,
        });
        s.gaps.push(Rect {
            x: 0,
            y: 1440,
            width: 2560,
            height: 480,
        });
        s.position = (100, 100);
    }
    let mut engine = InputEngine::new(mouse);
    let cancel = CancelFlag::new();

    // Target inside a gap is rejected without moving.
    let err = engine.move_to(500, 1600, Some(100), &cancel).unwrap_err();
    assert!(err.contains("display"));
    assert!(state.lock().unwrap().events.is_empty());

    // Target on secondary monitor at negative x succeeds.
    let pos = engine.move_to(-500, 800, Some(100), &cancel).unwrap();
    assert_eq!((pos.x, pos.y), (-500, 800));
    assert_eq!(state.lock().unwrap().position, (-500, 800));
}

#[test]
fn click_always_releases_button_even_when_press_fails() {
    let (mouse, state) = FakeMouse::new();
    state
        .lock()
        .unwrap()
        .failures
        .push(Event::Button(Button::Left, Direction::Press));
    let mut engine = InputEngine::new(mouse);
    let cancel = CancelFlag::new();

    assert!(engine.click(Button::Left, &cancel).is_err());
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Button(Button::Left, Direction::Press),
            Event::Button(Button::Left, Direction::Release),
        ]
    );
}

#[test]
fn double_click_sends_two_press_release_pairs() {
    let (mouse, state) = FakeMouse::new();
    let mut engine = InputEngine::new(mouse);
    let cancel = CancelFlag::new();

    engine.double_click(Button::Left, &cancel).unwrap();
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Button(Button::Left, Direction::Press),
            Event::Button(Button::Left, Direction::Release),
            Event::Button(Button::Left, Direction::Press),
            Event::Button(Button::Left, Direction::Release),
        ]
    );
}

#[test]
fn hold_releases_button_when_cancelled_mid_hold() {
    let (mut mouse, state) = FakeMouse::new();
    let cancel = CancelFlag::new();
    let cancel_on_press = cancel.clone();
    mouse.after_event = Some(Box::new(move |event| {
        if matches!(event, Event::Button(Button::Right, Direction::Press)) {
            cancel_on_press.cancel();
        }
    }));
    let mut engine = InputEngine::new(mouse);

    let err = engine.hold(Button::Right, 500, &cancel).unwrap_err();
    assert!(err.contains("cancelled"));
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Button(Button::Right, Direction::Press),
            Event::Button(Button::Right, Direction::Release),
        ]
    );
}

#[test]
fn drag_releases_button_when_cancelled_mid_motion() {
    let (mut mouse, state) = FakeMouse::new();
    let cancel = CancelFlag::new();
    let cancel_after_press = cancel.clone();
    let pressed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pressed_clone = pressed.clone();
    mouse.after_event = Some(Box::new(move |event| match event {
        Event::Button(Button::Left, Direction::Press) => {
            pressed_clone.store(true, std::sync::atomic::Ordering::Release);
        }
        Event::Move(_, _) if pressed_clone.load(std::sync::atomic::Ordering::Acquire) => {
            cancel_after_press.cancel();
        }
        _ => {}
    }));
    let mut engine = InputEngine::new(mouse);

    let err = engine
        .drag((100, 100), (600, 500), Button::Left, Some(200), &cancel)
        .unwrap_err();
    assert!(err.contains("cancelled"));
    let events = &state.lock().unwrap().events;
    assert_eq!(
        events.last(),
        Some(&Event::Button(Button::Left, Direction::Release))
    );
}

#[test]
fn scroll_validates_bounds_and_dispatches_single_steps() {
    let (mouse, state) = FakeMouse::new();
    let mut engine = InputEngine::new(mouse);
    let cancel = CancelFlag::new();

    assert!(engine.scroll(0, Axis::Vertical, &cancel).is_err());
    assert!(engine.scroll(101, Axis::Vertical, &cancel).is_err());
    assert!(engine.scroll(-101, Axis::Vertical, &cancel).is_err());

    engine.scroll(-3, Axis::Vertical, &cancel).unwrap();
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Scroll(-1, Axis::Vertical),
            Event::Scroll(-1, Axis::Vertical),
            Event::Scroll(-1, Axis::Vertical),
        ]
    );
}

#[test]
fn type_text_rejects_control_chars_and_stops_on_cancellation() {
    let (mut mouse, state) = FakeMouse::new();
    let cancel = CancelFlag::new();
    let cancel_after_first = cancel.clone();
    mouse.after_event = Some(Box::new(move |event| {
        if matches!(event, Event::Text(_)) {
            cancel_after_first.cancel();
        }
    }));
    let mut engine = InputEngine::new(mouse);

    assert!(
        engine
            .type_text("hello\nworld", 0, &CancelFlag::new())
            .is_err()
    );
    assert!(engine.type_text("", 0, &CancelFlag::new()).is_err());

    let err = engine.type_text("abc", 0, &cancel).unwrap_err();
    assert!(err.contains("cancelled"));
    assert_eq!(state.lock().unwrap().events, vec![Event::Text("a".into())]);
}

#[test]
fn key_combo_parses_and_releases_modifiers_in_reverse_even_on_error() {
    let combo = parse_key_combo("ctrl+shift+a").unwrap();
    assert_eq!(combo.modifiers, vec![Key::Control, Key::Shift]);

    assert!(parse_key_combo("").is_err());
    assert!(parse_key_combo("ctrl").is_err());
    assert!(parse_key_combo("ctrl+ctrl+a").is_err());
    assert!(parse_key_combo("a+ctrl").is_err());
    assert!(parse_key_combo("ctrl+nonexistent").is_err());

    let (mouse, state) = FakeMouse::new();
    state
        .lock()
        .unwrap()
        .failures
        .push(Event::Key(combo.key, Direction::Click));
    let mut engine = InputEngine::new(mouse);

    assert!(engine.key_combo(&combo, &CancelFlag::new()).is_err());
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Key(Key::Control, Direction::Press),
            Event::Key(Key::Shift, Direction::Press),
            Event::Key(combo.key, Direction::Click),
            Event::Key(Key::Shift, Direction::Release),
            Event::Key(Key::Control, Direction::Release),
        ]
    );
}
