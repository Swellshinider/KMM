use super::*;

fn test_identity(created: u64) -> Identity {
    Identity {
        pid: 42,
        thread: 43,
        created,
        class: "TestWindow".into(),
    }
}

#[test]
fn references_survive_refresh_but_not_destroyed_or_reused_handles() {
    let mut registry = Registry::new();
    let original = registry.register(123, test_identity(1));
    let same = registry.register(123, test_identity(1));
    assert_eq!(original.window_id, same.window_id);
    // SAFETY: callback only looks up our synthetic handle in this thread's registry.
    unsafe {
        destroyed(
            ptr::null_mut(),
            EVENT_OBJECT_DESTROY,
            123 as HWND,
            OBJID_WINDOW,
            0,
            0,
            0,
        );
    }
    assert!(!original.alive.load(Ordering::Acquire));
    let replacement = registry.register(123, test_identity(1));
    assert_ne!(original.window_id, replacement.window_id);
    let new_process = registry.register(123, test_identity(2));
    assert!(!replacement.alive.load(Ordering::Acquire));
    assert_ne!(replacement.window_id, new_process.window_id);
    assert!(registry.resolve(&original.window_id).is_err());
}

#[test]
fn child_destruction_does_not_invalidate_a_root_reference() {
    let mut registry = Registry::new();
    let target = registry.register(123, test_identity(1));
    // SAFETY: callback only reads our synthetic handle's weak token.
    unsafe {
        destroyed(
            ptr::null_mut(),
            EVENT_OBJECT_DESTROY,
            123 as HWND,
            -4,
            0,
            0,
            0,
        );
    }
    assert!(target.alive.load(Ordering::Acquire));
    drop(registry);
    assert!(!target.alive.load(Ordering::Acquire));
}

#[test]
fn primary_bounds_refuse_secondary_spanning_and_overflowing_windows() {
    let valid = DesktopBounds {
        x: 10,
        y: 20,
        width: 100,
        height: 80,
    };
    assert!(within_primary(valid, 1920, 1080));
    for bounds in [
        DesktopBounds { x: -1, ..valid },
        DesktopBounds { y: -1, ..valid },
        DesktopBounds { x: 1900, ..valid },
        DesktopBounds { y: 1050, ..valid },
        DesktopBounds { width: 0, ..valid },
        DesktopBounds {
            x: i32::MAX,
            width: u32::MAX,
            ..valid
        },
    ] {
        assert!(!within_primary(bounds, 1920, 1080));
    }
    assert!(!within_primary(valid, 0, 1080));
}

#[test]
fn cancelled_activation_never_touches_an_invalid_native_target() {
    let mut registry = Registry::new();
    let target = registry.register(0, test_identity(1));
    assert_eq!(
        activate(&target, || true).unwrap_err(),
        "Window activation cancelled"
    );
}

#[test]
fn denied_activation_times_out_and_cancellation_stops_polling() {
    let mut calls = 0;
    let result = wait_for_activation(
        Instant::now(),
        || false,
        || {
            calls += 1;
            Ok(None)
        },
    );
    assert_eq!(calls, 1);
    assert!(result.unwrap_err().contains("Windows denied activation"));
    let result = wait_for_activation(
        Instant::now() + ACTIVATION_TIMEOUT,
        || true,
        || panic!("Cancellation must stop foreground polling"),
    );
    assert_eq!(result.unwrap_err(), "Window activation cancelled");
}

#[test]
fn moving_to_primary_preserves_native_frame_insets_and_rejects_oversize() {
    let bounds = DesktopBounds {
        x: -1080,
        y: 960,
        width: 1080,
        height: 960,
    };
    assert_eq!(
        primary_origin(bounds, -1088, 952, 2560, 1440).unwrap(),
        (-8, -8)
    );
    assert!(primary_origin(bounds, -1088, 952, 1000, 1440).is_err());
    assert!(primary_origin(bounds, i32::MAX, 952, 2560, 1440).is_err());
    let mut registry = Registry::new();
    let target = registry.register(0, test_identity(1));
    assert_eq!(
        move_to_primary(&target, || true).unwrap_err(),
        "Window movement cancelled"
    );
}
