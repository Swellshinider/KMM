use super::*;

#[test]
fn a_null_successful_frame_waits_but_native_failures_are_not_hidden() {
    assert!(
        frame_result(Err(windows::core::Error::empty()))
            .unwrap()
            .is_none()
    );
    for code in [0x80004003u32, 0x80070005u32] {
        let error = windows::core::Error::new(
            windows::core::HRESULT(code as i32),
            "private target content",
        );
        assert_eq!(
            frame_result(Err(error)).unwrap_err(),
            format!("Capture frame is unavailable (HRESULT 0x{code:08X})")
        );
    }
}

#[test]
fn crop_validation_rejects_empty_overflowing_and_oversized_sources() {
    assert_eq!(
        validate_region(800, 600, None).unwrap(),
        Region {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        }
    );
    let crop = Region {
        x: 700,
        y: 500,
        width: 100,
        height: 100,
    };
    assert_eq!(validate_region(800, 600, Some(crop)).unwrap(), crop);
    for region in [
        Region { width: 0, ..crop },
        Region { height: 0, ..crop },
        Region { width: 101, ..crop },
        Region {
            y: u32::MAX,
            ..crop
        },
    ] {
        assert!(validate_region(800, 600, Some(region)).is_err());
    }
    for (width, height) in [(0, 1), (1, 0), (u32::MAX, u32::MAX)] {
        assert!(validate_region(width, height, None).is_err());
    }
    assert!(validate_region(3840, 2160, None).is_ok());
}

#[test]
fn output_size_defaults_to_native_1_to_1_and_scales_when_max_edge_is_set() {
    let crop = Region {
        x: 0,
        y: 0,
        width: 2560,
        height: 1440,
    };
    assert_eq!(output_size(crop, None), (2560, 1440));
    assert_eq!(output_size(crop, Some(1600)), (1600, 900));
    assert_eq!(output_size(crop, Some(4000)), (2560, 1440));
    assert_eq!(
        output_size(
            Region {
                x: 0,
                y: 0,
                width: 1,
                height: 10000
            },
            Some(1600)
        ),
        (1, 1600)
    );
}

#[test]
fn cancellation_and_deadline_checks_work() {
    let cancel = CancelFlag::new();
    assert!(check(&cancel, Instant::now() + CAPTURE_TIMEOUT).is_ok());
    assert!(
        check(&cancel, Instant::now())
            .unwrap_err()
            .contains("timed out")
    );
    cancel.cancel();
    assert!(
        check(&cancel, Instant::now() + CAPTURE_TIMEOUT)
            .unwrap_err()
            .contains("cancelled")
    );
}

#[test]
fn native_png_encoder_produces_valid_png_bytes_without_a_desktop() {
    let _apartment = Apartment::new().unwrap();
    let region = Region {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    let pixels = [0, 0, 255, 255].repeat(4);
    let png = encode_png(&pixels, region, 2, 2).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 2);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 2);
}

#[test]
fn capture_geometry_must_stay_stable_but_focus_can_change() {
    let before = WindowInfo {
        id: "1a04f2".into(),
        name: "fixture".into(),
        title: "fixture".into(),
        application: "fixture.exe".into(),
        pid: 1,
        monitor_id: 1,
        monitor_device: "primary".into(),
        bounds: crate::desktop::DesktopBounds {
            x: 100,
            y: 200,
            width: 800,
            height: 600,
        },
        rel_x: 100,
        rel_y: 200,
        dpi: 120,
        minimized: false,
        state: crate::window_ops::WindowState::Normal,
        foreground: false,
        single_monitor: true,
        on_primary: true,
    };
    let mut after = before.clone();
    after.foreground = true;
    unchanged(&before, &after).unwrap();
    after.bounds.x += 1;
    assert!(unchanged(&before, &after).is_err());
    after = before.clone();
    after.dpi = 144;
    assert!(unchanged(&before, &after).is_err());
    after = before.clone();
    after.minimized = true;
    assert!(unchanged(&before, &after).is_err());
}
