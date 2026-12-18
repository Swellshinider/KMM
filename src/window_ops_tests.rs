use super::*;

#[cfg(windows)]
fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(windows)]
#[test]
fn classifies_minimized_maximized_normal_and_every_slot() {
    let work = rect(0, 0, 2560, 1440);
    let free = rect(259, 188, 857, 616);
    assert_eq!(classify(free, work, false, false), WindowState::Normal);
    assert_eq!(classify(free, work, true, false), WindowState::Minimized);
    assert_eq!(classify(work, work, false, true), WindowState::Maximized);
    // A full-work-area window that is not zoomed is not a snap slot.
    assert_eq!(classify(work, work, false, false), WindowState::Normal);

    let cases = [
        (rect(0, 0, 1280, 1440), WindowState::Left),
        (rect(1280, 0, 1280, 1440), WindowState::Right),
        (rect(0, 0, 1280, 720), WindowState::TopLeft),
        (rect(1280, 0, 1280, 720), WindowState::TopRight),
        (rect(0, 720, 1280, 720), WindowState::BottomLeft),
        (rect(1280, 720, 1280, 720), WindowState::BottomRight),
    ];
    for (bounds, expected) in cases {
        assert_eq!(classify(bounds, work, false, false), expected);
    }
}

#[cfg(windows)]
#[test]
fn snap_matching_tolerates_frame_rounding_but_not_real_offsets() {
    let work = rect(0, 0, 2560, 1440);
    assert_eq!(
        classify(rect(2, -1, 1284, 1445), work, false, false),
        WindowState::Left
    );
    assert_eq!(
        classify(rect(40, 0, 1280, 1440), work, false, false),
        WindowState::Normal
    );
}

#[cfg(windows)]
#[test]
fn classification_follows_monitors_at_negative_origins_and_odd_sizes() {
    let work = rect(-1080, 40, 1080, 1841);
    let bottom_right = rect(-540, 40 + 920, 540, 921);
    assert_eq!(
        classify(bottom_right, work, false, false),
        WindowState::BottomRight
    );
}

#[test]
fn snap_path_uses_the_verified_graph() {
    use WindowState::*;
    assert_eq!(snap_path(Left, Left).unwrap(), vec![]);
    assert_eq!(snap_path(Normal, Left).unwrap(), vec![("win+left", Left)]);
    assert_eq!(
        snap_path(Normal, TopRight).unwrap(),
        vec![("win+right", Right), ("win+up", TopRight)]
    );
    assert_eq!(
        snap_path(TopLeft, Normal).unwrap(),
        vec![("win+down", Left), ("win+right", Normal)]
    );
    assert_eq!(
        snap_path(Maximized, Normal).unwrap(),
        vec![("win+down", Normal)]
    );
    assert_eq!(
        snap_path(BottomRight, BottomLeft).unwrap(),
        vec![("win+left", BottomLeft)]
    );
}

#[test]
fn snap_path_rejects_minimized_and_unreachable_states() {
    assert!(snap_path(WindowState::Minimized, WindowState::Left).is_err());
    assert!(snap_path(WindowState::Normal, WindowState::Minimized).is_err());
}
