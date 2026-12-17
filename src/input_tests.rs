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
    let err = engine
        .move_to(500, 1600, Some(100), ExecutionMode::Human, &cancel)
        .unwrap_err();
    assert!(err.contains("display"));
    assert!(state.lock().unwrap().events.is_empty());

    // Target on secondary monitor at negative x succeeds.
    let pos = engine
        .move_to(-500, 800, Some(100), ExecutionMode::Human, &cancel)
        .unwrap();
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
        .drag(
            (100, 100),
            (600, 500),
            Button::Left,
            Some(200),
            ExecutionMode::Human,
            &cancel,
        )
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
            .type_text(
                "hello\nworld",
                Some(0),
                ExecutionMode::Instant,
                &CancelFlag::new()
            )
            .is_err()
    );
    assert!(
        engine
            .type_text("", Some(0), ExecutionMode::Instant, &CancelFlag::new())
            .is_err()
    );

    let err = engine
        .type_text("abc", Some(0), ExecutionMode::Instant, &cancel)
        .unwrap_err();
    assert!(err.contains("cancelled"));
    assert_eq!(state.lock().unwrap().events, vec![Event::Text("a".into())]);
}

#[test]
fn instant_mode_moves_and_drags_directly_without_curve_steps() {
    let (mouse, state) = FakeMouse::new();
    let mut engine = InputEngine::new(mouse);
    let cancel = CancelFlag::new();

    // Still validates duration bounds even in instant mode.
    assert!(
        engine
            .move_to(500, 400, Some(50), ExecutionMode::Instant, &cancel)
            .is_err()
    );
    assert!(state.lock().unwrap().events.is_empty());

    let pos = engine
        .move_to(500, 400, None, ExecutionMode::Instant, &cancel)
        .unwrap();
    assert_eq!((pos.x, pos.y), (500, 400));
    assert_eq!(state.lock().unwrap().events, vec![Event::Move(500, 400)]);

    state.lock().unwrap().events.clear();
    let pos = engine
        .drag(
            (200, 200),
            (700, 600),
            Button::Left,
            None,
            ExecutionMode::Instant,
            &cancel,
        )
        .unwrap();
    assert_eq!((pos.x, pos.y), (700, 600));
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Move(200, 200),
            Event::Button(Button::Left, Direction::Press),
            Event::Move(700, 600),
            Event::Button(Button::Left, Direction::Release),
        ]
    );
}

#[test]
fn human_typing_simulates_adjacent_typos_and_reconstructs_exact_text() {
    let (mouse, state) = FakeMouse::new();
    let mut engine = InputEngine::with_seed(mouse, 12345);
    let cancel = CancelFlag::new();
    let text = "Hello World 12345! Testando digitacao humana com acentos: acao, coracao, rapido. "
        .repeat(5);

    let stats = engine
        .type_text(&text, Some(0), ExecutionMode::Human, &cancel)
        .unwrap();
    assert_eq!(stats.chars, text.chars().count());
    assert!(stats.typos > 0, "expected at least one simulated typo");

    let events = state.lock().unwrap().events.clone();
    // Replay typed characters and backspaces to verify the final text is exact.
    let mut buffer = String::new();
    let mut backspaces = 0usize;
    for (idx, event) in events.iter().enumerate() {
        match event {
            Event::Text(s) => buffer.push_str(s),
            Event::Key(Key::Backspace, Direction::Click) => {
                backspaces += 1;
                let wrong = buffer.pop().expect("backspace must delete mistyped char");
                let next_correct = match events.get(idx + 1) {
                    Some(Event::Text(s)) => s.chars().next().unwrap(),
                    other => panic!("expected correct char after backspace, got {other:?}"),
                };
                assert_ne!(wrong, next_correct);
                let neighbors = crate::typing::keyboard_neighbors(next_correct)
                    .expect("mistyped char must have neighbors");
                assert!(
                    neighbors.contains(&wrong.to_ascii_lowercase()),
                    "wrong char '{wrong}' is not a QWERTY neighbor of '{next_correct}'"
                );
                assert_eq!(wrong.is_uppercase(), next_correct.is_uppercase());
            }
            other => panic!("unexpected event during human typing: {other:?}"),
        }
    }
    assert_eq!(backspaces, stats.typos);
    assert_eq!(buffer, text);
}

#[test]
fn human_typing_uses_non_instant_default_cadence_while_instant_is_immediate() {
    let (mouse, state) = FakeMouse::new();
    let mut engine = InputEngine::with_seed(mouse, 7);
    let cancel = CancelFlag::new();

    let stats = engine
        .type_text("abc", None, ExecutionMode::Instant, &cancel)
        .unwrap();
    assert_eq!(stats, TypeStats { chars: 3, typos: 0 });
    assert_eq!(
        state.lock().unwrap().events,
        vec![
            Event::Text("a".into()),
            Event::Text("b".into()),
            Event::Text("c".into()),
        ]
    );

    let started = Instant::now();
    let stats = engine
        .type_text("abc", None, ExecutionMode::Human, &cancel)
        .unwrap();
    assert_eq!(stats.chars, 3);
    assert!(
        started.elapsed() >= Duration::from_millis(80),
        "human typing should not finish instantaneously (elapsed {:?})",
        started.elapsed()
    );
}

#[test]
fn instant_typing_honors_explicit_char_delay_without_typos() {
    let (mouse, state) = FakeMouse::new();
    let mut engine = InputEngine::with_seed(mouse, 1);
    let started = Instant::now();
    let stats = engine
        .type_text("abc", Some(40), ExecutionMode::Instant, &CancelFlag::new())
        .unwrap();
    assert_eq!(stats, TypeStats { chars: 3, typos: 0 });
    // Two gaps of exactly 40 ms; no delay after the last character.
    assert!(started.elapsed() >= Duration::from_millis(80));
    assert_eq!(state.lock().unwrap().events.len(), 3);
}

#[test]
fn human_typing_cancels_cleanly_mid_typo() {
    let (mut mouse, state) = FakeMouse::new();
    let cancel = CancelFlag::new();
    let cancel_on_bs = cancel.clone();
    mouse.after_event = Some(Box::new(move |event| {
        if matches!(event, Event::Key(Key::Backspace, Direction::Click)) {
            cancel_on_bs.cancel();
        }
    }));
    let mut engine = InputEngine::with_seed(mouse, 12345);
    let text = "abcdefghijklmnopqrstuvwxyz".repeat(4);

    let err = engine
        .type_text(&text, Some(0), ExecutionMode::Human, &cancel)
        .unwrap_err();
    assert!(err.contains("cancelled"));
    assert_eq!(
        state.lock().unwrap().events.last(),
        Some(&Event::Key(Key::Backspace, Direction::Click))
    );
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
