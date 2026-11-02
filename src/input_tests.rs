use super::*;
use crate::test_support::{Event, FakeMouse};

#[cfg(windows)]
#[tokio::test]
async fn windows_input_thread_uses_physical_coordinates() {
    use windows_sys::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        GetThreadDpiAwarenessContext,
    };
    let (client, _worker) = MouseClient::spawn(|| {
        use_physical_pixels()?;
        // SAFETY: queries only the current thread's DPI context and compares documented handles.
        assert_ne!(
            unsafe {
                AreDpiAwarenessContextsEqual(
                    GetThreadDpiAwarenessContext(),
                    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                )
            },
            0
        );
        Ok(FakeMouse::new().0)
    })
    .unwrap();
    client
        .execute(Operation::Position, CancellationToken::new())
        .await
        .unwrap();
}

#[test]
fn invalid_operations_emit_no_input() {
    let (mut mouse, state) = FakeMouse::new();
    for operation in [
        Operation::Move {
            x: -1,
            y: 0,
            duration_ms: None,
        },
        Operation::Move {
            x: 1000,
            y: 0,
            duration_ms: None,
        },
        Operation::Move {
            x: 100,
            y: 100,
            duration_ms: Some(0),
        },
        Operation::Move {
            x: 100,
            y: 100,
            duration_ms: Some(5001),
        },
        Operation::Scroll {
            amount: i32::MAX,
            axis: Axis::Vertical,
        },
        Operation::Scroll {
            amount: i32::MIN,
            axis: Axis::Vertical,
        },
    ] {
        assert!(perform(&mut mouse, operation, || false).is_err());
    }
    state.lock().unwrap().position = (-100, 100);
    for operation in [
        Operation::Move {
            x: 100,
            y: 100,
            duration_ms: None,
        },
        Operation::Click(Button::Left),
        Operation::Scroll {
            amount: 1,
            axis: Axis::Vertical,
        },
    ] {
        assert!(perform(&mut mouse, operation, || false).is_err());
    }
    assert_eq!(
        perform(&mut mouse, Operation::Position, || false)
            .unwrap()
            .x,
        -100
    );
    state.lock().unwrap().display = (0, 800);
    assert!(perform(&mut mouse, Operation::Position, || false).is_err());
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn moves_reach_a_secondary_monitor_with_a_negative_origin() {
    let (mut mouse, state) = FakeMouse::new();
    let desktop = Rect {
        x: -800,
        y: 0,
        width: 1800,
        height: 800,
    };
    state.lock().unwrap().desktop = Some(desktop);
    let position = perform(
        &mut mouse,
        Operation::Move {
            x: -700,
            y: 50,
            duration_ms: Some(100),
        },
        || false,
    )
    .unwrap();
    assert_eq!((position.x, position.y), (-700, 50));
    assert_eq!(position.desktop, desktop);
    assert_eq!((position.width, position.height), (1000, 800));
    // A cursor that starts on the secondary can move back to the primary.
    perform(
        &mut mouse,
        Operation::Move {
            x: 10,
            y: 10,
            duration_ms: Some(100),
        },
        || false,
    )
    .unwrap();
    assert_eq!(state.lock().unwrap().position, (10, 10));
}

#[test]
fn targets_outside_the_desktop_or_in_a_gap_emit_no_input() {
    let (mut mouse, state) = FakeMouse::new();
    {
        let mut state = state.lock().unwrap();
        state.desktop = Some(Rect {
            x: -800,
            y: -200,
            width: 1800,
            height: 1000,
        });
        // Monitors differ in height, leaving an empty corner above the primary's left half.
        state.gaps = vec![Rect {
            x: -800,
            y: -200,
            width: 800,
            height: 200,
        }];
    }
    for (x, y) in [(-801, 0), (1000, 0), (0, -201), (0, 800), (-700, -100)] {
        let operation = Operation::Move {
            x,
            y,
            duration_ms: None,
        };
        assert!(perform(&mut mouse, operation, || false).is_err(), "{x},{y}");
    }
    // A cursor stranded in a gap cannot start input.
    state.lock().unwrap().position = (-700, -100);
    assert!(perform(&mut mouse, Operation::Click(Button::Left), || false).is_err());
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn same_position_and_zero_scroll_emit_no_input() {
    let (mut mouse, state) = FakeMouse::new();
    perform(
        &mut mouse,
        Operation::Move {
            x: 100,
            y: 100,
            duration_ms: None,
        },
        || false,
    )
    .unwrap();
    perform(
        &mut mouse,
        Operation::Scroll {
            amount: 0,
            axis: Axis::Horizontal,
        },
        || false,
    )
    .unwrap();
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn click_failure_attempts_release_and_returns_error() {
    for failed_direction in [Direction::Press, Direction::Release] {
        let (mut mouse, state) = FakeMouse::new();
        state
            .lock()
            .unwrap()
            .failures
            .push(Event::Button(Button::Left, failed_direction));
        assert!(perform(&mut mouse, Operation::Click(Button::Left), || false).is_err());
        let events = &state.lock().unwrap().events;
        assert_eq!(events[0], Event::Button(Button::Left, Direction::Press));
        assert_eq!(events[1], Event::Button(Button::Left, Direction::Release));
        assert_eq!(
            events.last(),
            Some(&Event::Button(Button::Left, Direction::Release))
        );
        assert_eq!(
            events.len(),
            if failed_direction == Direction::Release {
                3
            } else {
                2
            }
        );
    }
}

#[test]
fn cancelled_request_emits_no_input() {
    let (mut mouse, state) = FakeMouse::new();
    assert!(perform(&mut mouse, Operation::Click(Button::Left), || true).is_err());
    assert!(state.lock().unwrap().events.is_empty());
}

#[test]
fn scrolling_stops_after_cancellation_or_a_partial_failure() {
    let (mut mouse, state) = FakeMouse::new();
    let operation = Operation::Scroll {
        amount: -100,
        axis: Axis::Vertical,
    };
    assert!(
        perform(&mut mouse, operation, || !state
            .lock()
            .unwrap()
            .events
            .is_empty())
        .unwrap_err()
        .contains("cancelled")
    );
    assert_eq!(
        state.lock().unwrap().events,
        [Event::Scroll(-1, Axis::Vertical)]
    );
    let (mut mouse, state) = FakeMouse::new();
    state
        .lock()
        .unwrap()
        .failures
        .push(Event::Scroll(-1, Axis::Vertical));
    assert!(perform(&mut mouse, operation, || false).is_err());
    assert_eq!(
        state.lock().unwrap().events,
        [Event::Scroll(-1, Axis::Vertical)]
    );
}

#[tokio::test]
async fn request_cancellation_stops_motion_between_updates() {
    let (mut mouse, state) = FakeMouse::new();
    let token = CancellationToken::new();
    let cancelled = token.clone();
    mouse.after_move = Some(Box::new(move || cancelled.cancel()));
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        client.execute(
            Operation::Move {
                x: 800,
                y: 600,
                duration_ms: Some(5000),
            },
            token,
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(error.contains("cancelled"));
    let state = state.lock().unwrap();
    assert_eq!(state.events.len(), 1);
    assert_ne!(state.position, (800, 600));
}

#[tokio::test]
async fn worker_serializes_motion_and_click() {
    let (mut mouse, state) = FakeMouse::new();
    let (started, ready) = oneshot::channel();
    let mut started = Some(started);
    mouse.after_move = Some(Box::new(move || {
        if let Some(started) = started.take() {
            let _ = started.send(());
        }
    }));
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let mover = client.clone();
    let movement = tokio::spawn(async move {
        mover
            .execute(
                Operation::Move {
                    x: 500,
                    y: 400,
                    duration_ms: Some(100),
                },
                CancellationToken::new(),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), ready)
        .await
        .unwrap()
        .unwrap();
    client
        .execute(Operation::Click(Button::Right), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        movement.await.unwrap().unwrap(),
        Position {
            x: 500,
            y: 400,
            width: 1000,
            height: 800,
            desktop: Rect::at_origin(1000, 800)
        }
    );
    let events = &state.lock().unwrap().events;
    let length = events.len();
    assert_eq!(events[length - 3], Event::Move(500, 400));
    assert_eq!(
        events[length - 2],
        Event::Button(Button::Right, Direction::Press)
    );
    assert_eq!(
        events[length - 1],
        Event::Button(Button::Right, Direction::Release)
    );
}

#[tokio::test]
async fn shutdown_stops_active_motion_and_discards_pending_input() {
    let (mut mouse, state) = FakeMouse::new();
    let (started, ready) = oneshot::channel();
    let mut started = Some(started);
    mouse.after_move = Some(Box::new(move || {
        if let Some(started) = started.take() {
            let _ = started.send(());
        }
    }));
    let (client, worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let mover = client.clone();
    let movement = tokio::spawn(async move {
        mover
            .execute(
                Operation::Move {
                    x: 800,
                    y: 600,
                    duration_ms: Some(5000),
                },
                CancellationToken::new(),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), ready)
        .await
        .unwrap()
        .unwrap();
    let (reply, response) = oneshot::channel();
    assert!(
        client
            .sender
            .try_send(Work::Input(Request {
                operation: Operation::Click(Button::Left),
                cancelled: CancellationToken::new(),
                reply
            }))
            .is_ok()
    );
    drop(worker);
    assert!(movement.await.unwrap().is_err());
    assert!(response.await.is_err());
    let state = state.lock().unwrap();
    assert_ne!(state.position, (800, 600));
    assert!(
        state
            .events
            .iter()
            .all(|event| matches!(event, Event::Move(_, _)))
    );
}

#[tokio::test]
async fn backend_initialization_and_input_errors_reach_caller() {
    let (client, _worker) =
        MouseClient::spawn(|| Err::<FakeMouse, _>("No desktop access".into())).unwrap();
    assert_eq!(
        client
            .execute(Operation::Position, CancellationToken::new())
            .await
            .unwrap_err(),
        "No desktop access"
    );
    let (mouse, state) = FakeMouse::new();
    state
        .lock()
        .unwrap()
        .failures
        .push(Event::Scroll(1, Axis::Vertical));
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    assert!(
        client
            .execute(
                Operation::Scroll {
                    amount: 1,
                    axis: Axis::Vertical
                },
                CancellationToken::new()
            )
            .await
            .unwrap_err()
            .contains("fake input failure")
    );
}

#[tokio::test]
async fn transaction_holds_worker_until_drop_and_preserves_queue_limit() {
    let (mouse, state) = FakeMouse::new();
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let mut transaction = client.transaction(CancellationToken::new()).await.unwrap();
    transaction
        .execute(Operation::Move {
            x: 500,
            y: 400,
            duration_ms: Some(100),
        })
        .await
        .unwrap();
    let (reply, response) = oneshot::channel();
    client
        .sender
        .try_send(Work::Input(Request {
            operation: Operation::Click(Button::Right),
            cancelled: CancellationToken::new(),
            reply,
        }))
        .ok()
        .unwrap();
    assert!(
        client
            .execute(Operation::Position, CancellationToken::new())
            .await
            .unwrap_err()
            .contains("busy")
    );
    assert!(
        state
            .lock()
            .unwrap()
            .events
            .iter()
            .all(|event| matches!(event, Event::Move(_, _)))
    );
    transaction
        .execute(Operation::Click(Button::Left))
        .await
        .unwrap();
    assert_eq!(transaction.click_state(), ClickState::Sent);
    drop(transaction);
    tokio::time::timeout(Duration::from_secs(1), response)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let events = &state.lock().unwrap().events;
    assert_eq!(
        events[events.len() - 4..],
        [
            Event::Button(Button::Left, Direction::Press),
            Event::Button(Button::Left, Direction::Release),
            Event::Button(Button::Right, Direction::Press),
            Event::Button(Button::Right, Direction::Release),
        ]
    );
}

#[tokio::test]
async fn transaction_cancellation_stops_motion_and_does_not_send_click() {
    let (mut mouse, state) = FakeMouse::new();
    let cancelled = CancellationToken::new();
    let stop = cancelled.clone();
    mouse.after_move = Some(Box::new(move || stop.cancel()));
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let mut transaction = client.transaction(cancelled).await.unwrap();
    assert!(
        transaction
            .execute(Operation::Move {
                x: 800,
                y: 600,
                duration_ms: Some(5000)
            })
            .await
            .is_err()
    );
    assert!(
        transaction
            .execute(Operation::Click(Button::Left))
            .await
            .is_err()
    );
    assert_eq!(transaction.click_state(), ClickState::NotSent);
    drop(transaction);
    client
        .execute(Operation::Position, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(state.lock().unwrap().events.len(), 1);
}

#[tokio::test]
async fn transaction_deadline_includes_queue_wait_and_releases_worker() {
    let (mouse, state) = FakeMouse::new();
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let mut first = client.transaction(CancellationToken::new()).await.unwrap();
    let result = client
        .transaction_until(
            CancellationToken::new(),
            Instant::now() + Duration::from_millis(20),
        )
        .await;
    assert!(matches!(result, Err(error) if error.contains("deadline")));
    first.execute(Operation::Position).await.unwrap();
    drop(first);
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match client
                .execute(Operation::Position, CancellationToken::new())
                .await
            {
                Err(error) if error.contains("busy") => {
                    tokio::time::sleep(Duration::from_millis(1)).await
                }
                result => {
                    result.unwrap();
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    let mut next = client.transaction(CancellationToken::new()).await.unwrap();
    next.execute(Operation::Position).await.unwrap();
    assert!(state.lock().unwrap().events.is_empty());
    drop(next);
    let mut expired = client
        .transaction_until(
            CancellationToken::new(),
            Instant::now() + Duration::from_millis(20),
        )
        .await
        .unwrap();
    assert!(
        expired
            .execute(Operation::Move {
                x: 800,
                y: 600,
                duration_ms: Some(5000)
            })
            .await
            .is_err()
    );
    assert_eq!(expired.click_state(), ClickState::NotSent);
    drop(expired);
    client
        .execute(Operation::Position, CancellationToken::new())
        .await
        .unwrap();
}

#[tokio::test]
async fn transaction_partial_click_is_uncertain_and_always_releases() {
    for direction in [Direction::Press, Direction::Release] {
        let (mouse, state) = FakeMouse::new();
        state
            .lock()
            .unwrap()
            .failures
            .push(Event::Button(Button::Left, direction));
        let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
        let mut transaction = client.transaction(CancellationToken::new()).await.unwrap();
        assert!(
            transaction
                .execute(Operation::Click(Button::Left))
                .await
                .is_err()
        );
        assert_eq!(transaction.click_state(), ClickState::Unknown);
        let events = &state.lock().unwrap().events;
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == Event::Button(Button::Left, Direction::Press))
                .count(),
            1
        );
        assert_eq!(
            events.last(),
            Some(&Event::Button(Button::Left, Direction::Release))
        );
    }
}

#[tokio::test]
async fn shutdown_aborts_lease_and_discards_queued_input() {
    let (mouse, state) = FakeMouse::new();
    let (client, _worker) = MouseClient::spawn(move || Ok(mouse)).unwrap();
    let mut transaction = client.transaction(CancellationToken::new()).await.unwrap();
    let (reply, response) = oneshot::channel();
    client
        .sender
        .try_send(Work::Input(Request {
            operation: Operation::Click(Button::Right),
            cancelled: CancellationToken::new(),
            reply,
        }))
        .ok()
        .unwrap();
    client.shutdown_token().cancel();
    assert!(
        transaction
            .execute(Operation::Click(Button::Left))
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(1), response)
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(transaction.click_state(), ClickState::NotSent);
    assert!(state.lock().unwrap().events.is_empty());
}

fn state_of(state: &AtomicU8) -> u8 {
    state.load(Ordering::Acquire)
}

#[test]
fn chords_always_release_control() {
    for failed in [
        Event::Key(Key::Control, Direction::Press),
        Event::Key(letter('a'), Direction::Click),
        Event::Key(Key::Control, Direction::Release),
    ] {
        let (mut mouse, events) = FakeMouse::new();
        events.lock().unwrap().failures.push(failed);
        let state = AtomicU8::new(0);
        let input = Typed::Key(Keystroke::SelectAll);
        assert!(type_checked(&mut mouse, &input, || false, || Ok(()), &state).is_err());
        let recorded = events.lock().unwrap().events.clone();
        assert_eq!(
            recorded.last(),
            Some(&Event::Key(Key::Control, Direction::Release))
        );
        assert_eq!(state_of(&state), 1);
    }
}

#[test]
fn keystrokes_send_the_expected_keys_and_finish_as_sent() {
    for (keystroke, expected) in [
        (
            Keystroke::NextTab,
            vec![
                Event::Key(Key::Control, Direction::Press),
                Event::Key(Key::PageDown, Direction::Click),
                Event::Key(Key::Control, Direction::Release),
            ],
        ),
        (
            Keystroke::Enter,
            vec![Event::Key(Key::Return, Direction::Click)],
        ),
        (
            Keystroke::Delete,
            vec![Event::Key(Key::Delete, Direction::Click)],
        ),
    ] {
        let (mut mouse, events) = FakeMouse::new();
        let state = AtomicU8::new(0);
        type_checked(
            &mut mouse,
            &Typed::Key(keystroke),
            || false,
            || Ok(()),
            &state,
        )
        .unwrap();
        assert_eq!(events.lock().unwrap().events, expected);
        assert_eq!(state_of(&state), 2);
    }
}

#[test]
fn control_characters_in_text_emit_nothing() {
    for text in ["a\nb", "tab\there", "nul\0", "\u{1b}"] {
        let (mut mouse, events) = FakeMouse::new();
        let state = AtomicU8::new(0);
        let input = Typed::Text(text.into());
        assert!(type_checked(&mut mouse, &input, || false, || Ok(()), &state).is_err());
        assert!(events.lock().unwrap().events.is_empty());
        assert_eq!(state_of(&state), 0);
    }
}

#[test]
fn failed_window_check_emits_no_keys() {
    let (mut mouse, events) = FakeMouse::new();
    let state = AtomicU8::new(0);
    let input = Typed::Key(Keystroke::FocusAddressBar);
    let result = type_checked(
        &mut mouse,
        &input,
        || false,
        || Err("lost focus".into()),
        &state,
    );
    assert_eq!(result, Err("lost focus".into()));
    assert!(events.lock().unwrap().events.is_empty());
    assert_eq!(state_of(&state), 0);
}

#[test]
fn typing_stops_between_characters_and_stays_uncertain() {
    let (mut mouse, events) = FakeMouse::new();
    let state = AtomicU8::new(0);
    let checks = std::cell::Cell::new(0);
    // The first check runs before any key; the next two allow "ab", then typing is cancelled.
    let cancelled = || {
        checks.set(checks.get() + 1);
        checks.get() > 4
    };
    let input = Typed::Text("abcdef".into());
    assert!(type_checked(&mut mouse, &input, cancelled, || Ok(()), &state).is_err());
    let typed: Vec<_> = events.lock().unwrap().events.clone();
    assert!(!typed.is_empty() && typed.len() < 6, "{typed:?}");
    assert_eq!(state_of(&state), 1);
}
