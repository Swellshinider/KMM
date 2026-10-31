use super::*;

fn geometry() -> ContentGeometry {
    ContentGeometry {
        pid: 1,
        root: 1,
        content: 2,
        x: 100,
        y: 150,
        width: 1000,
        height: 750,
        monitor: Rect::at_origin(1920, 1080),
    }
}

#[test]
fn css_points_use_dpr_once_and_stay_inside_content() {
    let geometry = geometry();
    geometry.validate_viewport(800.0, 600.0, 1.25).unwrap();
    assert_eq!(geometry.point(20.0, 40.0, 1.25).unwrap(), (125, 200));
    assert_eq!(geometry.point(0.0, 0.0, 1.25).unwrap(), (100, 150));
    for (x, y, dpr) in [
        (-1.0, 0.0, 1.25),
        (-0.1, 0.0, 1.25),
        (0.0, -1.0, 1.25),
        (800.0, 0.0, 1.25),
        (0.0, 600.0, 1.25),
        (f64::NAN, 0.0, 1.25),
        (0.0, f64::INFINITY, 1.25),
        (1.0, 1.0, 0.0),
        (1.0, 1.0, -1.0),
        (1.0, 1.0, f64::NAN),
    ] {
        assert!(geometry.point(x, y, dpr).is_err(), "{x} {y} {dpr}");
    }
}

#[test]
fn inconsistent_scales_and_monitor_spanning_geometry_are_rejected() {
    let mut geometry = geometry();
    assert!(geometry.validate_viewport(800.0, 600.0, 1.0).is_err());
    assert!(geometry.validate_viewport(0.0, 600.0, 1.25).is_err());
    assert!(geometry.validate_viewport(800.0, f64::NAN, 1.25).is_err());
    geometry.x = -100;
    assert!(geometry.point(100.0, 100.0, 1.25).is_err());
    geometry.x = 1500;
    assert!(geometry.validate_viewport(800.0, 600.0, 1.25).is_err());
    geometry.x = i32::MAX;
    assert!(geometry.point(1.0, 1.0, 1.0).is_err());
}

#[test]
fn content_on_a_secondary_monitor_is_accepted_only_when_wholly_inside_it() {
    // Secondary monitor left of the primary: x in -1920..0.
    let mut geometry = geometry();
    geometry.monitor = Rect {
        x: -1920,
        y: 0,
        width: 1920,
        height: 1080,
    };
    geometry.x = -1100;
    geometry.validate_viewport(800.0, 600.0, 1.25).unwrap();
    assert_eq!(geometry.point(20.0, 40.0, 1.25).unwrap(), (-1075, 200));
    geometry.x = -500; // 1000 px wide: crosses x = 0, so it spans two monitors
    assert!(geometry.validate_viewport(800.0, 600.0, 1.25).is_err());
    geometry.x = 100; // wholly on the primary but this monitor is the secondary
    assert!(geometry.point(1.0, 1.0, 1.25).is_err());
}
